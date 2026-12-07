// SPDX-License-Identifier: CC0-1.0

//! The `FleetAttributes` contract, over the wire: what the service decides for a fleet
//! the request left unset, that create and describe report the SAME record, that every
//! ARN it mints names the owning account, that `UpdateFleetAttributes` is persisted, and
//! that a deleted fleet stops being reported.
//!
//! The harness (`GameLift`, `REGION`, `gamelift_arn`, `wait_for_due_transitions`) is the
//! one `hosting_loop` already drives the production dispatch path with.

use serde_json::{json, Value};

use super::hosting_loop::{
    anywhere_fleet, create_fleet, ec2_fleet, error_code, error_message, gamelift_arn,
    wait_for_due_transitions, GameLift, REGION,
};

/// The custom location every Anywhere fleet in this suite is deployed to, which
/// `CreateFleet` requires for that compute type.
const CUSTOM_LOCATION: &str = "custom-attributes";

/// The `FleetAttributes` `DescribeFleetAttributes` reports for one fleet.
async fn describe_fleet(gamelift: &GameLift, fleet_id: &str) -> Value {
    let described = gamelift
        .ok("DescribeFleetAttributes", json!({"FleetIds": [fleet_id]}))
        .await;
    described["FleetAttributes"][0].clone()
}

/// A member the request leaves unset is decided by the service, stored on the fleet, and
/// reported by every projection of it: `CreateFleet`'s response and `DescribeFleetAttributes`
/// carry the same record.
///
/// The values a row sets are drawn from the modelled enums — `CertificateType`
/// (DISABLED | GENERATED) and `PlayerGatewayMode` (DISABLED | ENABLED | REQUIRED), from
/// `smithy_query shape=CertificateType,PlayerGatewayMode` — so each enum is exercised on
/// values beyond the defaults, and the rows differ in compute type, in which members the
/// request sets and in the size of `MetricGroups`.
#[tokio::test]
async fn fleet_attributes_defaults_are_decided_once_and_reported_by_every_read() {
    struct Case {
        label: &'static str,
        request: Value,
        certificate_type: &'static str,
        metric_groups: Value,
        player_gateway_mode: &'static str,
    }

    let cases = vec![
        Case {
            label: "Anywhere, nothing set",
            request: anywhere_fleet("defaults-anywhere", &[CUSTOM_LOCATION]),
            certificate_type: "DISABLED",
            metric_groups: json!(["default"]),
            player_gateway_mode: "DISABLED",
        },
        Case {
            label: "EC2, nothing set",
            request: ec2_fleet("defaults-ec2"),
            certificate_type: "DISABLED",
            metric_groups: json!(["default"]),
            player_gateway_mode: "DISABLED",
        },
        Case {
            label: "EC2 asking for a generated certificate",
            request: json!({
                "Name": "generated-certificate",
                "ComputeType": "EC2",
                "ScriptId": "script-attributes",
                "EC2InstanceType": "r6i.large",
                "CertificateConfiguration": {"CertificateType": "GENERATED"},
            }),
            certificate_type: "GENERATED",
            metric_groups: json!(["default"]),
            player_gateway_mode: "DISABLED",
        },
        Case {
            label: "Anywhere naming its own metric group",
            request: json!({
                "Name": "own-metric-group",
                "ComputeType": "ANYWHERE",
                "Locations": [{"Location": CUSTOM_LOCATION}],
                "MetricGroups": ["team-metrics"],
            }),
            certificate_type: "DISABLED",
            metric_groups: json!(["team-metrics"]),
            player_gateway_mode: "DISABLED",
        },
        Case {
            label: "Anywhere naming no metric group at all",
            request: json!({
                "Name": "no-metric-group",
                "ComputeType": "ANYWHERE",
                "Locations": [{"Location": CUSTOM_LOCATION}],
                "MetricGroups": [],
            }),
            certificate_type: "DISABLED",
            metric_groups: json!([]),
            player_gateway_mode: "DISABLED",
        },
        Case {
            label: "EC2 with player gateway enabled",
            request: json!({
                "Name": "player-gateway-enabled",
                "ComputeType": "EC2",
                "BuildId": "build-attributes",
                "EC2InstanceType": "c5.large",
                "PlayerGatewayMode": "ENABLED",
            }),
            certificate_type: "DISABLED",
            metric_groups: json!(["default"]),
            player_gateway_mode: "ENABLED",
        },
        Case {
            label: "Anywhere with player gateway required and a certificate",
            request: json!({
                "Name": "player-gateway-required",
                "ComputeType": "ANYWHERE",
                "Locations": [{"Location": CUSTOM_LOCATION}],
                "PlayerGatewayMode": "REQUIRED",
                "CertificateConfiguration": {"CertificateType": "GENERATED"},
                "MetricGroups": ["required-metrics"],
            }),
            certificate_type: "GENERATED",
            metric_groups: json!(["required-metrics"]),
            player_gateway_mode: "REQUIRED",
        },
    ];

    let gamelift = GameLift::new();
    for case in cases {
        let label = case.label;
        let created = gamelift.ok("CreateFleet", case.request.clone()).await;
        let attributes = created["FleetAttributes"].clone();
        let fleet_id = attributes["FleetId"]
            .as_str()
            .expect("CreateFleet must report a FleetId")
            .to_string();

        assert_eq!(
            attributes["CertificateConfiguration"],
            json!({"CertificateType": case.certificate_type}),
            "case {label:?}: CreateFleet must report the fleet's certificate configuration, got {}",
            attributes["CertificateConfiguration"]
        );
        assert_eq!(
            attributes["MetricGroups"], case.metric_groups,
            "case {label:?}: CreateFleet must report the fleet's metric group, got {}",
            attributes["MetricGroups"]
        );
        assert_eq!(
            attributes["PlayerGatewayMode"],
            json!(case.player_gateway_mode),
            "case {label:?}: CreateFleet must report the fleet's player gateway mode, got {}",
            attributes["PlayerGatewayMode"]
        );
        // `FleetAttributes$TerminationTime` is "a time stamp indicating when this data
        // object was terminated", so a fleet that has not been terminated reports none:
        // the member is served from the record, never invented.
        assert!(
            attributes["TerminationTime"].is_null(),
            "case {label:?}: a fleet that has not been terminated must report no TerminationTime, got {}",
            attributes["TerminationTime"]
        );

        // The describe path serves the SAME stored record, member for member. Read it
        // past the span the fleet-creation workflow is due on, so the only member the
        // clock may have moved — `Status`, which a managed fleet starts `NEW` in and the
        // workflow leaves `ACTIVE` — has settled, and compare against the created record
        // with that settled status.
        wait_for_due_transitions();
        let mut expected = attributes.clone();
        expected["Status"] = json!("ACTIVE");
        let described = describe_fleet(&gamelift, &fleet_id).await;
        assert_eq!(
            described, expected,
            "case {label:?}: DescribeFleetAttributes must report the record CreateFleet reported, got {described}"
        );

        // And so does the unfiltered list, which reports every fleet of the account.
        let listed = gamelift.ok("DescribeFleetAttributes", json!({})).await;
        let from_list = listed["FleetAttributes"]
            .as_array()
            .expect("DescribeFleetAttributes must report a list")
            .iter()
            .find(|fleet| fleet["FleetId"] == json!(&fleet_id))
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            from_list, expected,
            "case {label:?}: the unfiltered describe must report the same record, got {from_list}"
        );
    }
}

/// Every ARN this service mints carries the account that owns the resource in the
/// account segment, so a client can recover the owning account from the ARN and match it
/// against an IAM resource pattern.
///
/// The rows are the resource kinds the fleet path mints an ARN for; the account is
/// `engine::emulator_account_id()`, the one account every emulated response presents.
#[tokio::test]
async fn every_minted_arn_names_the_owning_account() {
    let gamelift = GameLift::new();
    let created = gamelift
        .ok(
            "CreateFleet",
            json!({
                "Name": "arn-fleet",
                "ComputeType": "EC2",
                "BuildId": "build-arn",
                "EC2InstanceType": "c5.large",
                "EC2InboundPermissions": [
                    {"FromPort": 7777, "ToPort": 7780, "IpRange": "0.0.0.0/0", "Protocol": "UDP"}
                ],
            }),
        )
        .await;
    let fleet = created["FleetAttributes"].clone();
    let fleet_id = fleet["FleetId"]
        .as_str()
        .expect("CreateFleet must report a FleetId")
        .to_string();
    let script_fleet = gamelift
        .ok(
            "CreateFleet",
            json!({
                "Name": "arn-script-fleet",
                "ComputeType": "EC2",
                "ScriptId": "script-arn",
                "EC2InstanceType": "c5.large",
            }),
        )
        .await;

    wait_for_due_transitions();
    let described = describe_fleet(&gamelift, &fleet_id).await;
    let session = gamelift
        .ok(
            "CreateGameSession",
            json!({"FleetId": &fleet_id, "MaximumPlayerSessionCount": 2}),
        )
        .await;
    let game_session_id = session["GameSession"]["GameSessionId"]
        .as_str()
        .expect("CreateGameSession must report a GameSessionId")
        .to_string();
    wait_for_due_transitions();
    let player = gamelift
        .ok(
            "CreatePlayerSession",
            json!({"GameSessionId": &game_session_id, "PlayerId": "player-arn"}),
        )
        .await;

    let cases: Vec<(&str, Value)> = vec![
        ("CreateFleet FleetArn", fleet["FleetArn"].clone()),
        ("CreateFleet BuildArn", fleet["BuildArn"].clone()),
        (
            "CreateFleet ScriptArn",
            script_fleet["FleetAttributes"]["ScriptArn"].clone(),
        ),
        (
            "DescribeFleetAttributes FleetArn",
            described["FleetArn"].clone(),
        ),
        (
            "CreateGameSession GameSessionId",
            json!(&game_session_id),
        ),
        (
            "CreateGameSession FleetArn",
            session["GameSession"]["FleetArn"].clone(),
        ),
        (
            "CreatePlayerSession FleetArn",
            player["PlayerSession"]["FleetArn"].clone(),
        ),
    ];

    let account = engine::emulator_account_id();
    for (label, arn) in cases {
        let arn = arn.as_str().unwrap_or("").to_string();
        let segments: Vec<&str> = arn.split(':').collect();
        assert!(
            segments.len() >= 6,
            "case {label:?}: an ARN must have the six ARN segments, got {arn:?}"
        );
        assert_eq!(
            segments.get(4).copied().unwrap_or_default(),
            account,
            "case {label:?}: the account segment must name the owning account, got {arn:?}"
        );
        assert_eq!(
            segments.get(2).copied().unwrap_or_default(),
            "gamelift",
            "case {label:?}: the service segment must be gamelift, got {arn:?}"
        );
        assert_eq!(
            segments.get(3).copied().unwrap_or_default(),
            REGION,
            "case {label:?}: the region segment must be the signed-for region, got {arn:?}"
        );
    }

    // The documented format, rebuilt from the id, is exactly what the fleet reports.
    assert_eq!(
        fleet["FleetArn"],
        json!(gamelift_arn(&format!("fleet/{fleet_id}"))),
        "the fleet ARN must be the documented format with the account populated, got {}",
        fleet["FleetArn"]
    );
}

/// `UpdateFleetAttributes` writes the members the request names into the fleet record and
/// leaves every other member as it was, so the next describe serves the updated fleet.
#[tokio::test]
async fn update_fleet_attributes_is_persisted_on_the_fleet_record() {
    struct Case {
        label: &'static str,
        update: Value,
        /// The members the update must change, as they must read back.
        expected: Vec<(&'static str, Value)>,
    }

    let cases = vec![
        Case {
            label: "description only",
            update: json!({"Description": "updated by the test"}),
            expected: vec![("Description", json!("updated by the test"))],
        },
        Case {
            label: "protection policy FullProtection",
            update: json!({"NewGameSessionProtectionPolicy": "FullProtection"}),
            expected: vec![("NewGameSessionProtectionPolicy", json!("FullProtection"))],
        },
        Case {
            label: "protection policy NoProtection",
            update: json!({"NewGameSessionProtectionPolicy": "NoProtection"}),
            expected: vec![("NewGameSessionProtectionPolicy", json!("NoProtection"))],
        },
        Case {
            label: "name only",
            update: json!({"Name": "renamed-by-the-test"}),
            expected: vec![("Name", json!("renamed-by-the-test"))],
        },
        Case {
            label: "a new metric group",
            update: json!({"MetricGroups": ["moved-metrics"]}),
            expected: vec![("MetricGroups", json!(["moved-metrics"]))],
        },
        Case {
            label: "out of every metric group",
            update: json!({"MetricGroups": []}),
            expected: vec![("MetricGroups", json!([]))],
        },
        Case {
            label: "a resource creation limit policy",
            update: json!({
                "ResourceCreationLimitPolicy": {
                    "NewGameSessionsPerCreator": 4,
                    "PolicyPeriodInMinutes": 10,
                }
            }),
            expected: vec![(
                "ResourceCreationLimitPolicy",
                json!({"NewGameSessionsPerCreator": 4, "PolicyPeriodInMinutes": 10}),
            )],
        },
        Case {
            label: "an Anywhere configuration",
            update: json!({"AnywhereConfiguration": {"Cost": "0.5"}}),
            expected: vec![("AnywhereConfiguration", json!({"Cost": "0.5"}))],
        },
        Case {
            label: "several members at once",
            update: json!({
                "Description": "several at once",
                "NewGameSessionProtectionPolicy": "FullProtection",
                "MetricGroups": ["several-metrics"],
            }),
            expected: vec![
                ("Description", json!("several at once")),
                ("NewGameSessionProtectionPolicy", json!("FullProtection")),
                ("MetricGroups", json!(["several-metrics"])),
            ],
        },
        Case {
            label: "no mutable member at all",
            update: json!({}),
            expected: vec![],
        },
    ];

    let gamelift = GameLift::new();
    for case in cases {
        let label = case.label;
        let fleet_id =
            create_fleet(&gamelift, anywhere_fleet("update-target", &[CUSTOM_LOCATION])).await;
        let before = describe_fleet(&gamelift, &fleet_id).await;

        let mut request = case.update.clone();
        request["FleetId"] = json!(&fleet_id);
        let updated = gamelift.ok("UpdateFleetAttributes", request).await;
        assert_eq!(
            updated,
            json!({
                "FleetId": &fleet_id,
                "FleetArn": gamelift_arn(&format!("fleet/{fleet_id}")),
            }),
            "case {label:?}: UpdateFleetAttributes must report the updated fleet's identifiers, got {updated}"
        );

        let after = describe_fleet(&gamelift, &fleet_id).await;
        for (member, value) in &case.expected {
            assert_eq!(
                &after[member], value,
                "case {label:?}: {member} must read back as the update set it, got {}",
                after[member]
            );
        }
        // Every member the update did not name is untouched.
        let changed: Vec<&str> = case.expected.iter().map(|(member, _)| *member).collect();
        let mut expected_record = before.clone();
        for (member, value) in &case.expected {
            expected_record[member] = value.clone();
        }
        assert_eq!(
            after, expected_record,
            "case {label:?}: the update must change only {changed:?}, got {after}"
        );
    }
}

/// An update is refused when there is no fleet to update, or when the fleet it names is
/// being torn down.
#[tokio::test]
async fn update_fleet_attributes_refuses_an_absent_or_deleting_fleet() {
    let gamelift = GameLift::new();

    let (status, code) = gamelift
        .err(
            "UpdateFleetAttributes",
            json!({"FleetId": "fleet-does-not-exist", "Description": "nope"}),
        )
        .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "NotFoundException"),
        "an update of an unknown fleet must be refused: got {status} {code}"
    );

    // A managed EC2 fleet passes through DELETING while its instances are shut down.
    let fleet_id = create_fleet(&gamelift, ec2_fleet("deleting-update-target")).await;
    gamelift
        .ok("DeleteFleet", json!({"FleetId": &fleet_id}))
        .await;
    let (status, code) = gamelift
        .err(
            "UpdateFleetAttributes",
            json!({"FleetId": &fleet_id, "Description": "too late"}),
        )
        .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "InvalidFleetStatusException"),
        "an update of a fleet being deleted must be refused: got {status} {code}"
    );
}

/// `DeleteFleet` "deletes all resources and information related to a fleet and shuts down
/// any currently running fleet instances": a fleet with no instances for the service to
/// shut down is gone as soon as the call returns, while one whose instances it manages
/// passes through `DELETING` — carrying its termination time — and leaves state when the
/// deletion completes. Either way, a fleet that has left state is reported by no describe.
#[tokio::test]
async fn a_deleted_fleet_stops_being_reported_once_its_deletion_completes() {
    struct Case {
        label: &'static str,
        request: Value,
        /// Whether the deletion still has instances to shut down, so the fleet is
        /// reported as `DELETING` before it leaves state.
        passes_through_deleting: bool,
    }

    let cases = vec![
        Case {
            label: "Anywhere fleet: no managed instances",
            request: anywhere_fleet("delete-anywhere", &[CUSTOM_LOCATION]),
            passes_through_deleting: false,
        },
        Case {
            label: "managed EC2 fleet",
            request: ec2_fleet("delete-ec2"),
            passes_through_deleting: true,
        },
    ];

    for case in cases {
        let label = case.label;
        let gamelift = GameLift::new();
        let fleet_id = create_fleet(&gamelift, case.request.clone()).await;
        gamelift
            .ok("DeleteFleet", json!({"FleetId": &fleet_id}))
            .await;

        if case.passes_through_deleting {
            let described = describe_fleet(&gamelift, &fleet_id).await;
            assert_eq!(
                described["Status"],
                json!("DELETING"),
                "case {label:?}: the fleet must be reported as DELETING while it is torn down, got {described}"
            );
            assert!(
                described["TerminationTime"].is_number(),
                "case {label:?}: a fleet being deleted must carry its termination time, got {described}"
            );
            wait_for_due_transitions();
        }

        let listed = gamelift.ok("DescribeFleetAttributes", json!({})).await;
        assert_eq!(
            listed["FleetAttributes"],
            json!([]),
            "case {label:?}: a deleted fleet must be reported by no describe, got {}",
            listed["FleetAttributes"]
        );
        // Naming a fleet that has left state selects nothing: "Attribute objects are
        // returned only for fleets that currently exist."
        let named = gamelift
            .ok("DescribeFleetAttributes", json!({"FleetIds": [&fleet_id]}))
            .await;
        assert_eq!(
            named["FleetAttributes"],
            json!([]),
            "case {label:?}: a describe that names a fleet that has left state must report an empty page, got {named}"
        );
    }
}

/// `DescribeFleetLocationAttributes` "retrieves information on a fleet's REMOTE locations,
/// including life-cycle status": one `LocationAttributes` object per requested location the
/// fleet has, out of the one record the create wrote.
///
/// The fleet's HOME Region is no remote location of it, so it is reported by no row — the
/// asymmetry that model states, since `CreateFleetOutput$LocationStates` is documented the
/// other way ("This list includes an entry for the fleet's home Region"). "Location data is
/// returned in the order that it is requested"; "to get data for all locations, provide a
/// fleet identifier only".
///
/// `Locations` selects AMONG the fleet's own locations, so an entry naming a location the
/// fleet does not deploy to is refused with the modelled `NotFoundException` rather than
/// narrowing the answer to nothing — `locations_the_fleet_does_not_have_are_refused` below
/// walks that refusal.
///
/// The rows differ along what the read generalises over: how the request selects locations
/// (none named, one named, several named in an order of the caller's own, reversed), and
/// whether a selected location is the fleet's home Region.
#[tokio::test]
async fn a_fleets_remote_locations_are_reported_as_requested() {
    let gamelift = GameLift::new();
    // The two custom locations this fleet is deployed to, beside the home Region its create
    // records for it. `CreateLocation`'s `LocationName` is modelled
    // `^custom-[A-Za-z0-9\-]+$`, len 8..64.
    let (first, second) = ("custom-remote-one", "custom-remote-two");
    for location in [first, second] {
        gamelift
            .ok("CreateLocation", json!({"LocationName": location}))
            .await;
    }
    let fleet_id = create_fleet(
        &gamelift,
        anywhere_fleet("remote-locations", &[first, second]),
    )
    .await;

    /// The `(Location, Status)` pairs one answer reports, as a client reads them off it.
    fn reported(answered: &Value) -> Vec<(String, String)> {
        answered["LocationAttributes"]
            .as_array()
            .map(|attributes| {
                attributes
                    .iter()
                    .map(|entry| {
                        let state = &entry["LocationState"];
                        (
                            state["Location"].as_str().unwrap_or_default().to_string(),
                            state["Status"].as_str().unwrap_or_default().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
    // "All fleets are placed in NEW status on creation" for a managed fleet; an Anywhere
    // fleet, whose compute the service neither owns nor launches, is ACTIVE at once.
    let active = |location: &str| (location.to_string(), "ACTIVE".to_string());

    struct Case {
        label: &'static str,
        /// What the request selects beside the fleet, or `None` for a request that names no
        /// location at all.
        locations: Option<Vec<&'static str>>,
        expected: Vec<(String, String)>,
    }
    let cases = vec![
        Case {
            label: "no location named: every remote location, and not the home Region",
            locations: None,
            expected: vec![active(first), active(second)],
        },
        Case {
            label: "one location named",
            locations: Some(vec![second]),
            expected: vec![active(second)],
        },
        Case {
            label: "both named, in the order they are requested",
            locations: Some(vec![second, first]),
            expected: vec![active(second), active(first)],
        },
        Case {
            label: "the same two named the other way round, reported that way round",
            locations: Some(vec![first, second]),
            expected: vec![active(first), active(second)],
        },
        Case {
            label: "the fleet's own home Region, which is no remote location of it",
            locations: Some(vec![REGION]),
            expected: Vec::new(),
        },
    ];

    for case in cases {
        let label = case.label;
        let mut request = json!({"FleetId": &fleet_id});
        if let Some(locations) = &case.locations {
            request["Locations"] = json!(locations);
        }
        let answered = gamelift
            .ok("DescribeFleetLocationAttributes", request.clone())
            .await;
        let got = reported(&answered);
        assert_eq!(
            got, case.expected,
            "case {label:?}: expected {:?}, got {got:?} ({answered})",
            case.expected
        );
        // Every answer names the fleet it is about, by both handles that service knows it by.
        assert_eq!(
            (
                answered["FleetId"].as_str(),
                answered["FleetArn"].as_str(),
            ),
            (
                Some(fleet_id.as_str()),
                Some(gamelift_arn(&format!("fleet/{fleet_id}")).as_str()),
            ),
            "case {label:?}: the answer must name the fleet it is about, got {answered}"
        );
        // No page is handed out, so no token is: `Limit`'s own doc is "this limit is not
        // currently enforced".
        assert!(
            answered["NextToken"].is_null(),
            "case {label:?}: expected no pagination token, got {answered}"
        );
    }

    // A fleet this service does not hold is the modelled `NotFoundException` rather than an
    // empty page: the caller named a resource that is not there.
    let absent = "fleet-00000000-0000-4000-8000-000000000000";
    let (status, answered) = gamelift
        .call(
            "DescribeFleetLocationAttributes",
            &json!({"FleetId": absent}),
        )
        .await;
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "NotFoundException"),
        "a fleet nothing created must be refused NotFoundException, got {status} {answered}"
    );
    assert_eq!(
        error_message(&answered),
        format!("Fleet {absent} is not found"),
        "the refusal must name the identifier the caller supplied, got {answered}"
    );

    // And a token this service never minted is refused as the request fault it is, in the one
    // sentence every paginated reader of this service answers that with.
    let (status, answered) = gamelift
        .call(
            "DescribeFleetLocationAttributes",
            &json!({"FleetId": &fleet_id, "NextToken": "not-a-token"}),
        )
        .await;
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "InvalidRequestException"),
        "a token this service never minted must be refused, got {status} {answered}"
    );
    assert_eq!(
        error_message(&answered),
        "NextToken is not a pagination token this service issued.",
        "the refusal must read as every other paginated reader's does, got {answered}"
    );
}

/// The `Location`s a `DescribeFleetLocationAttributes` answer reports, in the order it
/// reports them.
fn reported_locations(answered: &Value) -> Vec<String> {
    answered["LocationAttributes"]
        .as_array()
        .map(|attributes| {
            attributes
                .iter()
                .map(|entry| {
                    entry["LocationState"]["Location"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// What one row of the location-filter walk must be answered with.
enum Filtered {
    /// Every named location is one of the fleet's, so the read is served and reports these
    /// locations in this order.
    Reports(Vec<String>),
    /// A named location the fleet does not deploy to: the read is refused with the modelled
    /// `NotFoundException` naming THIS location, the first such entry in request order.
    NotFoundAt(String),
    /// The list is outside the published constraints of `Locations`, so the request walk
    /// refuses it before the read runs.
    OutsideTheConstraints,
}

/// `Locations` selects among the locations OF THAT FLEET: a named location the fleet does not
/// deploy to — one never added to it, or one no longer part of it — is a resource that is not
/// there, so the read is refused with HTTP 400 `NotFoundException`
/// (`smithy_query operation=DescribeFleetLocationAttributes`: `NotFoundException`, client
/// error, httpError 400) rather than answered with a success a caller cannot tell from "that
/// location is the fleet's and reported nothing". The refusal names the fleet identifier and
/// the location the REQUEST supplied.
///
/// The rows differ along what the rule generalises over: where in the list the absent entry
/// sits (its only entry, the first of several, a middle one, the last), how many entries are
/// absent and in which order (the first one in request order is the one refused), the kind of
/// location named (a stored custom location no fleet location was added for, a custom name no
/// location resource carries at all, an Amazon Web Services Region the fleet is not deployed
/// to, the fleet's own home Region), the number of entries — up to the published maximum of
/// `Locations` (`smithy_query shape=LocationList`: len 1..100) and one past it — the fleet's
/// compute type, and which form of `FleetIdOrArn` names the fleet.
#[tokio::test]
async fn a_location_the_fleet_does_not_have_is_refused_rather_than_narrowing_the_answer() {
    let gamelift = GameLift::new();
    // Three custom location resources: two the fleet is deployed to and one that exists as a
    // location but that no fleet location was ever added for. `CreateLocation`'s
    // `LocationName` is modelled `^custom-[A-Za-z0-9\-]+$`, len 8..64.
    let (held_one, held_two, spare) = ("custom-filter-one", "custom-filter-two", "custom-spare");
    for location in [held_one, held_two, spare] {
        gamelift
            .ok("CreateLocation", json!({"LocationName": location}))
            .await;
    }
    // A name no location resource carries at all, and an Amazon Web Services Region neither
    // fleet below is deployed to. Both satisfy `LocationStringModel`
    // (`smithy_query shape=LocationStringModel`: len 1..64, pattern `^[A-Za-z0-9\-]+$`).
    let (unknown, other_region) = ("custom-never-created", "eu-central-1");

    let anywhere = create_fleet(
        &gamelift,
        anywhere_fleet("location-filter", &[held_one, held_two]),
    )
    .await;
    // A managed fleet deployed to its home Region only: it has no remote location at all, so
    // every entry but its home Region is one it does not have.
    let managed = create_fleet(&gamelift, ec2_fleet("location-filter-ec2")).await;
    let anywhere_arn = gamelift_arn(&format!("fleet/{anywhere}"));
    // The published maximum number of entries (len 1..100), all of them the same location the
    // fleet has, with the last one absent: the list is at its bound and still refused.
    let mut at_the_bound: Vec<String> = vec![held_one.to_string(); 99];
    at_the_bound.push(spare.to_string());
    let past_the_bound: Vec<String> = vec![held_one.to_string(); 101];

    struct Case {
        label: &'static str,
        /// The `FleetId` the request carries, in either form `FleetIdOrArn` accepts.
        selector: String,
        locations: Vec<String>,
        expected: Filtered,
    }
    let owned = |locations: &[&str]| -> Vec<String> {
        locations.iter().map(|name| (*name).to_string()).collect()
    };
    let cases = vec![
        Case {
            label: "its only entry is a stored location the fleet is not deployed to",
            selector: anywhere.clone(),
            locations: owned(&[spare]),
            expected: Filtered::NotFoundAt(spare.to_string()),
        },
        Case {
            label: "its only entry is a name no location resource carries",
            selector: anywhere.clone(),
            locations: owned(&[unknown]),
            expected: Filtered::NotFoundAt(unknown.to_string()),
        },
        Case {
            label: "an Amazon Web Services Region the fleet is not deployed to",
            selector: anywhere.clone(),
            locations: owned(&[other_region]),
            expected: Filtered::NotFoundAt(other_region.to_string()),
        },
        Case {
            label: "the absent entry last, after a location the fleet has",
            selector: anywhere.clone(),
            locations: owned(&[held_one, spare]),
            expected: Filtered::NotFoundAt(spare.to_string()),
        },
        Case {
            label: "the absent entry first, before a location the fleet has",
            selector: anywhere.clone(),
            locations: owned(&[spare, held_one]),
            expected: Filtered::NotFoundAt(spare.to_string()),
        },
        Case {
            label: "the absent entry between two locations the fleet has",
            selector: anywhere.clone(),
            locations: owned(&[held_one, spare, held_two]),
            expected: Filtered::NotFoundAt(spare.to_string()),
        },
        Case {
            label: "two absent entries: the first in request order is the one refused",
            selector: anywhere.clone(),
            locations: owned(&[spare, unknown]),
            expected: Filtered::NotFoundAt(spare.to_string()),
        },
        Case {
            label: "the same two absent entries the other way round",
            selector: anywhere.clone(),
            locations: owned(&[unknown, spare]),
            expected: Filtered::NotFoundAt(unknown.to_string()),
        },
        Case {
            label: "the fleet named by its ARN rather than its id",
            selector: anywhere_arn.clone(),
            locations: owned(&[spare]),
            expected: Filtered::NotFoundAt(spare.to_string()),
        },
        Case {
            label: "a managed fleet deployed to its home Region only",
            selector: managed.clone(),
            locations: owned(&[spare]),
            expected: Filtered::NotFoundAt(spare.to_string()),
        },
        Case {
            label: "a managed fleet asked about its own home Region, which it has",
            selector: managed.clone(),
            locations: owned(&[REGION]),
            expected: Filtered::Reports(Vec::new()),
        },
        Case {
            label: "the fleet's own home Region, a location it has but no remote location",
            selector: anywhere.clone(),
            locations: owned(&[REGION]),
            expected: Filtered::Reports(Vec::new()),
        },
        Case {
            label: "locations the fleet has, reported in the order they are requested",
            selector: anywhere.clone(),
            locations: owned(&[held_two, held_one]),
            expected: Filtered::Reports(owned(&[held_two, held_one])),
        },
        Case {
            label: "the fleet by ARN, asked about a location it has",
            selector: anywhere_arn.clone(),
            locations: owned(&[held_one]),
            expected: Filtered::Reports(owned(&[held_one])),
        },
        Case {
            label: "the published maximum number of entries, the last of them absent",
            selector: anywhere.clone(),
            locations: at_the_bound.clone(),
            expected: Filtered::NotFoundAt(spare.to_string()),
        },
        Case {
            label: "one entry past the published maximum",
            selector: anywhere.clone(),
            locations: past_the_bound.clone(),
            expected: Filtered::OutsideTheConstraints,
        },
    ];

    for case in &cases {
        let label = case.label;
        let request = json!({"FleetId": &case.selector, "Locations": &case.locations});
        let (status, body) = gamelift
            .call("DescribeFleetLocationAttributes", &request)
            .await;
        match &case.expected {
            Filtered::Reports(locations) => {
                assert_eq!(
                    status, 200,
                    "case {label:?}: a filter naming only locations the fleet has must be \
                     served, got HTTP {status} with body {body}"
                );
                let got = reported_locations(&body);
                assert_eq!(
                    &got, locations,
                    "case {label:?}: expected the locations {locations:?}, got {got:?} ({body})"
                );
            }
            Filtered::NotFoundAt(location) => {
                let got = format!("{}|{}", error_code(&body), error_message(&body));
                let wanted = format!(
                    "NotFoundException|Fleet {} is not present in location {location}",
                    case.selector
                );
                assert_eq!(
                    (status, got.as_str()),
                    (400, wanted.as_str()),
                    "case {label:?}: expected HTTP 400 with {wanted:?}, got HTTP {status} with \
                     {got:?}"
                );
            }
            Filtered::OutsideTheConstraints => {
                let got = error_code(&body);
                assert_eq!(
                    (status, got.as_str()),
                    (400, "ValidationException"),
                    "case {label:?}: a list outside the published constraints must be refused \
                     by the request walk, got HTTP {status} with body {body}"
                );
            }
        }

        // The read changed nothing: the fleet still reports exactly the remote locations it
        // was created with, whichever way the filtered call was answered.
        let unfiltered = gamelift
            .ok(
                "DescribeFleetLocationAttributes",
                json!({"FleetId": &anywhere}),
            )
            .await;
        let still = reported_locations(&unfiltered);
        assert_eq!(
            still,
            vec![held_one.to_string(), held_two.to_string()],
            "case {label:?}: the fleet's own locations must be untouched by the read, got \
             {still:?}"
        );
    }
}

/// How long a poll for a change the service owes its own clock waits before giving up.
///
/// Generous on purpose: it bounds nothing the cases below measure, since none of them asserts
/// on how long a transition took — only that the state the service owes is the state a later
/// read observes.
const POLL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

/// Look again at what `read` answers until `condition` holds of it, then return that answer;
/// fail with `what` when the deadline passes first.
///
/// The wait is for the CONDITION, never for a duration: the service decides for itself when a
/// location it is preparing or releasing comes due.
async fn poll_until<Read, Answered, Holds>(what: &str, mut read: Read, condition: Holds) -> Value
where
    Read: FnMut() -> Answered,
    Answered: std::future::Future<Output = Value>,
    Holds: Fn(&Value) -> bool,
{
    let deadline = std::time::Instant::now() + POLL_DEADLINE;
    loop {
        let answered = read().await;
        if condition(&answered) {
            return answered;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{what}: the condition never held; the last answer was {answered}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// The `(Location, Status, PlayerGatewayStatus)` triples a `LocationStateList` carries, in
/// the order the answer lists them.
fn location_states(states: &Value) -> Vec<(String, String, String)> {
    states
        .as_array()
        .map(|states| {
            states
                .iter()
                .map(|state| {
                    let read = |member: &str| {
                        state[member].as_str().unwrap_or_default().to_string()
                    };
                    (
                        read("Location"),
                        read("Status"),
                        read("PlayerGatewayStatus"),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `CreateFleetLocations` "adds remote locations to a fleet": the locations it adds go into
/// the ONE record the fleet holds, so the call reports exactly what it added and every later
/// read of that fleet's locations reports them too.
///
/// "This list does not include the fleet home Region or any remote locations that were
/// already added to the fleet", so a location the fleet already deploys to is neither added a
/// second time nor reported as added.
///
/// The rows differ along what the rule generalises over: how many locations one call names,
/// the kind of each (a custom location, an Amazon Web Services Region), whether a named
/// location is already one of the fleet's (a remote one, or its home Region), and whether one
/// call names the same location twice.
#[tokio::test]
async fn created_fleet_locations_go_into_the_record_every_read_reports() {
    /// The custom location every fleet in this suite starts out deployed to, and the custom
    /// locations the calls add. `CreateLocation`'s `LocationName` is modelled
    /// `^custom-[A-Za-z0-9\-]+$`, len 8..64.
    const HELD: &str = "custom-added-held";

    struct Case {
        label: &'static str,
        /// What the one `CreateFleetLocations` call names, in order.
        requested: Vec<&'static str>,
        /// The locations the call reports adding, in order.
        added: Vec<&'static str>,
    }
    let cases = vec![
        Case {
            label: "one new custom location",
            requested: vec!["custom-added-one"],
            added: vec!["custom-added-one"],
        },
        Case {
            label: "two new locations: a custom one and an Amazon Web Services Region",
            requested: vec!["custom-added-two", "eu-central-1"],
            added: vec!["custom-added-two", "eu-central-1"],
        },
        Case {
            label: "a remote location the fleet already deploys to",
            requested: vec![HELD],
            added: Vec::new(),
        },
        Case {
            label: "the fleet's own home Region, which it already deploys to",
            requested: vec![REGION],
            added: Vec::new(),
        },
        Case {
            label: "a new location named twice in the one call",
            requested: vec!["custom-added-twice", "custom-added-twice"],
            added: vec!["custom-added-twice"],
        },
        Case {
            label: "a new location beside one the fleet already deploys to",
            requested: vec![HELD, "custom-added-beside"],
            added: vec!["custom-added-beside"],
        },
    ];

    for case in &cases {
        let label = case.label;
        let gamelift = GameLift::new();
        let fleet_id = create_fleet(&gamelift, anywhere_fleet("added-locations", &[HELD])).await;

        let created = gamelift
            .ok(
                "CreateFleetLocations",
                json!({"FleetId": &fleet_id, "Locations": case.requested
                    .iter()
                    .map(|location| json!({"Location": location}))
                    .collect::<Vec<_>>()}),
            )
            .await;
        // Every answer names the fleet it is about, by both handles the service knows it by.
        assert_eq!(
            (created["FleetId"].as_str(), created["FleetArn"].as_str()),
            (
                Some(fleet_id.as_str()),
                Some(gamelift_arn(&format!("fleet/{fleet_id}")).as_str()),
            ),
            "case {label:?}: the answer must name the fleet it is about, got {created}"
        );
        // A fleet whose compute the service neither owns nor launches has no instance to
        // start in a new location, so the location is ready as soon as it is added; player
        // gateway is available in none of a fleet's locations unless the fleet turns it on.
        let expected_states: Vec<(String, String, String)> = case
            .added
            .iter()
            .map(|location| {
                (
                    (*location).to_string(),
                    "ACTIVE".to_string(),
                    "DISABLED".to_string(),
                )
            })
            .collect();
        let got = location_states(&created["LocationStates"]);
        assert_eq!(
            got, expected_states,
            "case {label:?}: expected the added locations {expected_states:?}, got {got:?} \
             ({created})"
        );

        // Read back: the fleet's remote locations are the one it was created with followed by
        // the ones this call added, each exactly once.
        let mut expected_locations = vec![HELD.to_string()];
        expected_locations.extend(case.added.iter().map(|location| (*location).to_string()));
        let described = gamelift
            .ok(
                "DescribeFleetLocationAttributes",
                json!({"FleetId": &fleet_id}),
            )
            .await;
        let reported = reported_locations(&described);
        assert_eq!(
            reported, expected_locations,
            "case {label:?}: expected the fleet's locations {expected_locations:?}, got \
             {reported:?} ({described})"
        );
        // And each added location answers a filter that names it, rather than the refusal a
        // location the fleet does not have gets.
        for location in &expected_locations {
            let filtered = gamelift
                .ok(
                    "DescribeFleetLocationAttributes",
                    json!({"FleetId": &fleet_id, "Locations": [location]}),
                )
                .await;
            let got = reported_locations(&filtered);
            assert_eq!(
                got,
                vec![location.clone()],
                "case {label:?}: the fleet's location {location:?} must answer a filter that \
                 names it, got {got:?} ({filtered})"
            );
        }

        // The same call again adds nothing: every location it names is one of the fleet's by
        // now, so nothing is re-created and the fleet's locations are unchanged.
        let repeated = gamelift
            .ok(
                "CreateFleetLocations",
                json!({"FleetId": &fleet_id, "Locations": case.requested
                    .iter()
                    .map(|location| json!({"Location": location}))
                    .collect::<Vec<_>>()}),
            )
            .await;
        let got = location_states(&repeated["LocationStates"]);
        assert_eq!(
            got,
            Vec::new(),
            "case {label:?}: a repeat must report no location added, got {got:?} ({repeated})"
        );
        let described = gamelift
            .ok(
                "DescribeFleetLocationAttributes",
                json!({"FleetId": &fleet_id}),
            )
            .await;
        let reported = reported_locations(&described);
        assert_eq!(
            reported, expected_locations,
            "case {label:?}: the repeat must leave the fleet's locations as they were, got \
             {reported:?}"
        );
    }

    // A fleet this service does not hold is the modelled `NotFoundException`, by the one
    // template this service's per-location plane answers a missing fleet with (asserted over
    // a table of identifiers and operations in `error_message_templates.rs`).
    let gamelift = GameLift::new();
    let absent = "fleet-00000000-0000-4000-8000-000000000000";
    let (status, body) = gamelift
        .call(
            "CreateFleetLocations",
            &json!({"FleetId": absent, "Locations": [{"Location": "eu-central-1"}]}),
        )
        .await;
    let got = format!("{}|{}", error_code(&body), error_message(&body));
    let wanted = format!("NotFoundException|Fleet {absent} is not found");
    assert_eq!(
        (status, got.as_str()),
        (400, wanted.as_str()),
        "a fleet nothing created must be refused: expected {wanted:?}, got HTTP {status} with \
         {got:?}"
    );
}

/// `DeleteFleetLocations` "removes locations from a multi-location fleet": the location, and
/// everything hosted in it, leaves the fleet — so a read that names it afterwards is refused
/// as naming a location the fleet does not have, and the fleet's other locations and
/// everything on them are untouched.
///
/// The rows differ along what the rule generalises over: how many of the fleet's locations
/// one call names and which of them (the first, the last, several at once), whether a named
/// location is one the fleet has at all, whether it is the fleet's home Region, and whether
/// one call names the same location twice.
#[tokio::test]
async fn deleting_a_fleet_location_takes_it_and_what_is_hosted_there_out_of_the_fleet() {
    /// The fleet's remote locations, in the order its create records them.
    const DEPLOYED: [&str; 3] = [
        "custom-deleted-one",
        "custom-deleted-two",
        "custom-deleted-three",
    ];

    /// What one `DeleteFleetLocations` call must be answered with.
    enum Deleted {
        /// The call is served and these locations leave the fleet, in this order.
        Removes(Vec<&'static str>),
        /// The named location is not one of the fleet's, so the modelled `NotFoundException`
        /// is the answer and nothing leaves the fleet.
        NotFoundAt(&'static str),
        /// The named location is the fleet's home Region, which this call cannot remove.
        RefusesTheHomeRegion(&'static str),
    }

    struct Case {
        label: &'static str,
        requested: Vec<&'static str>,
        expected: Deleted,
    }
    let cases = vec![
        Case {
            label: "the first of the fleet's remote locations",
            requested: vec![DEPLOYED[0]],
            expected: Deleted::Removes(vec![DEPLOYED[0]]),
        },
        Case {
            label: "the last of them",
            requested: vec![DEPLOYED[2]],
            expected: Deleted::Removes(vec![DEPLOYED[2]]),
        },
        Case {
            label: "two of them at once, in an order of the caller's own",
            requested: vec![DEPLOYED[2], DEPLOYED[0]],
            expected: Deleted::Removes(vec![DEPLOYED[2], DEPLOYED[0]]),
        },
        Case {
            label: "every remote location of the fleet",
            requested: DEPLOYED.to_vec(),
            expected: Deleted::Removes(DEPLOYED.to_vec()),
        },
        Case {
            label: "the same location named twice in the one call",
            requested: vec![DEPLOYED[1], DEPLOYED[1]],
            expected: Deleted::Removes(vec![DEPLOYED[1]]),
        },
        Case {
            label: "a location the fleet does not have",
            requested: vec!["custom-not-deployed"],
            expected: Deleted::NotFoundAt("custom-not-deployed"),
        },
        Case {
            label: "a location the fleet does not have, beside ones it does",
            requested: vec![DEPLOYED[0], "custom-not-deployed"],
            expected: Deleted::NotFoundAt("custom-not-deployed"),
        },
        Case {
            label: "the fleet's own home Region",
            requested: vec![REGION],
            expected: Deleted::RefusesTheHomeRegion(REGION),
        },
    ];

    for case in &cases {
        let label = case.label;
        let gamelift = GameLift::new();
        let fleet_id = create_fleet(&gamelift, anywhere_fleet("deleted-locations", &DEPLOYED)).await;
        // One compute registered in each of the fleet's locations: what is hosted in a
        // location must go with that location and with no other.
        for location in DEPLOYED {
            gamelift
                .ok(
                    "RegisterCompute",
                    json!({
                        "FleetId": &fleet_id,
                        "ComputeName": format!("compute-{location}"),
                        "Location": location,
                        "IpAddress": "10.0.0.4",
                    }),
                )
                .await;
        }

        let request = json!({"FleetId": &fleet_id, "Locations": &case.requested});
        let (status, body) = gamelift.call("DeleteFleetLocations", &request).await;
        let removed: Vec<&str> = match &case.expected {
            Deleted::Removes(removed) => {
                assert_eq!(
                    status, 200,
                    "case {label:?}: a call naming only locations of the fleet must be served, \
                     got HTTP {status} with body {body}"
                );
                // "The remote locations that are being deleted, with each location status set
                // to DELETING."
                let expected_states: Vec<(String, String, String)> = removed
                    .iter()
                    .map(|location| {
                        (
                            (*location).to_string(),
                            "DELETING".to_string(),
                            "DISABLED".to_string(),
                        )
                    })
                    .collect();
                let got = location_states(&body["LocationStates"]);
                assert_eq!(
                    got, expected_states,
                    "case {label:?}: expected the deleted locations {expected_states:?}, got \
                     {got:?} ({body})"
                );
                removed.clone()
            }
            Deleted::NotFoundAt(location) => {
                let got = format!("{}|{}", error_code(&body), error_message(&body));
                let wanted =
                    format!("NotFoundException|Fleet {fleet_id} is not present in location {location}");
                assert_eq!(
                    (status, got.as_str()),
                    (400, wanted.as_str()),
                    "case {label:?}: expected HTTP 400 with {wanted:?}, got HTTP {status} with \
                     {got:?}"
                );
                Vec::new()
            }
            Deleted::RefusesTheHomeRegion(location) => {
                let got = format!("{}|{}", error_code(&body), error_message(&body));
                let wanted = format!(
                    "InvalidRequestException|Location {location} is the home Region of fleet \
                     {fleet_id} and cannot be deleted."
                );
                assert_eq!(
                    (status, got.as_str()),
                    (400, wanted.as_str()),
                    "case {label:?}: expected HTTP 400 with {wanted:?}, got HTTP {status} with \
                     {got:?}"
                );
                Vec::new()
            }
        };

        // The fleet's locations afterwards: short by exactly the deleted ones, in the order
        // the create recorded the rest. A fleet whose compute the service neither owns nor
        // launches has nothing left to shut down in a location, so the removal is complete
        // when the call returns.
        let surviving: Vec<String> = DEPLOYED
            .iter()
            .filter(|location| !removed.contains(*location))
            .map(|location| (*location).to_string())
            .collect();
        let described = gamelift
            .ok(
                "DescribeFleetLocationAttributes",
                json!({"FleetId": &fleet_id}),
            )
            .await;
        let reported = reported_locations(&described);
        assert_eq!(
            reported, surviving,
            "case {label:?}: expected the fleet's locations {surviving:?}, got {reported:?} \
             ({described})"
        );

        for location in DEPLOYED {
            let compute_name = format!("compute-{location}");
            let (status, body) = gamelift
                .call(
                    "DescribeFleetLocationAttributes",
                    &json!({"FleetId": &fleet_id, "Locations": [location]}),
                )
                .await;
            let (compute_status, compute_body) = gamelift
                .call(
                    "DescribeCompute",
                    &json!({"FleetId": &fleet_id, "ComputeName": &compute_name}),
                )
                .await;
            if removed.contains(&location) {
                // A location that has left the fleet is refused by the read that names it,
                // and the compute hosted there has gone with it.
                let got = format!("{}|{}", error_code(&body), error_message(&body));
                let wanted =
                    format!("NotFoundException|Fleet {fleet_id} is not present in location {location}");
                assert_eq!(
                    (status, got.as_str()),
                    (400, wanted.as_str()),
                    "case {label:?}: the deleted {location:?} must be refused: expected \
                     {wanted:?}, got HTTP {status} with {got:?}"
                );
                let got = format!("{}|{}", error_code(&compute_body), error_message(&compute_body));
                let wanted = format!("NotFoundException|Host ({compute_name}) not found.");
                assert_eq!(
                    (compute_status, got.as_str()),
                    (400, wanted.as_str()),
                    "case {label:?}: the compute hosted in the deleted {location:?} must have \
                     gone with it: expected {wanted:?}, got HTTP {compute_status} with {got:?}"
                );
            } else {
                assert_eq!(
                    (status, reported_locations(&body)),
                    (200, vec![location.to_string()]),
                    "case {label:?}: the surviving {location:?} must still be reported, got \
                     HTTP {status} with {body}"
                );
                assert_eq!(
                    (
                        compute_status,
                        compute_body["Compute"]["ComputeName"].as_str()
                    ),
                    (200, Some(compute_name.as_str())),
                    "case {label:?}: the compute hosted in the surviving {location:?} must be \
                     untouched, got HTTP {compute_status} with {compute_body}"
                );
            }
        }
    }

    // A fleet this service does not hold is the modelled `NotFoundException`, by the one
    // template this service's per-location plane answers a missing fleet with (asserted over
    // a table of identifiers and operations in `error_message_templates.rs`).
    let gamelift = GameLift::new();
    let absent = "fleet-00000000-0000-4000-8000-000000000000";
    let (status, body) = gamelift
        .call(
            "DeleteFleetLocations",
            &json!({"FleetId": absent, "Locations": ["eu-central-1"]}),
        )
        .await;
    let got = format!("{}|{}", error_code(&body), error_message(&body));
    let wanted = format!("NotFoundException|Fleet {absent} is not found");
    assert_eq!(
        (status, got.as_str()),
        (400, wanted.as_str()),
        "a fleet nothing created must be refused: expected {wanted:?}, got HTTP {status} with \
         {got:?}"
    );
}

/// A location of a MANAGED fleet has instances to start and to shut down, so its life cycle
/// takes the service's own span: it is added `NEW` and becomes `ACTIVE` once the instances
/// started there are ready, and a delete leaves it `DELETING` until it is released from the
/// fleet, after which the read that names it is refused.
///
/// Every wait below is a poll for the CONDITION the service owes its clock, so no case
/// depends on how fast the host runs.
#[tokio::test]
async fn a_managed_fleets_location_is_prepared_and_released_on_the_services_own_clock() {
    let gamelift = GameLift::new();
    let fleet_id = create_fleet(&gamelift, ec2_fleet("managed-locations")).await;
    // "All fleets are placed in NEW status on creation": locations can only be added to a
    // fleet that is live, so the fleet's own creation is waited out first.
    let fleet_status = || async {
        let described = gamelift
            .ok("DescribeFleetAttributes", json!({"FleetIds": [&fleet_id]}))
            .await;
        described["FleetAttributes"][0]["Status"].clone()
    };
    poll_until(
        "the created fleet must become ACTIVE",
        fleet_status,
        |status| status == &json!("ACTIVE"),
    )
    .await;

    // A fleet that is not live yet cannot be given locations: the modelled
    // `InvalidFleetStatusException`, which a second fleet still in NEW answers here.
    let new_fleet = create_fleet(&gamelift, ec2_fleet("managed-locations-new")).await;
    let (status, body) = gamelift
        .call(
            "CreateFleetLocations",
            &json!({"FleetId": &new_fleet, "Locations": [{"Location": "eu-central-1"}]}),
        )
        .await;
    let got = format!("{}|{}", error_code(&body), error_message(&body));
    let wanted = format!(
        "InvalidFleetStatusException|The target fleet must be in ACTIVE status; fleet \
         {new_fleet} is in NEW status."
    );
    assert_eq!(
        (status, got.as_str()),
        (400, wanted.as_str()),
        "a fleet that is not ACTIVE must be refused: expected {wanted:?}, got HTTP {status} \
         with {got:?}"
    );

    // "If successful, this operation returns the list of added locations with their status
    // set to NEW. Amazon GameLift Servers initiates the process of starting an instance in
    // each added location."
    let added = "eu-central-1";
    let created = gamelift
        .ok(
            "CreateFleetLocations",
            json!({"FleetId": &fleet_id, "Locations": [{"Location": added}]}),
        )
        .await;
    let got = location_states(&created["LocationStates"]);
    assert_eq!(
        got,
        vec![(
            added.to_string(),
            "NEW".to_string(),
            "DISABLED".to_string()
        )],
        "a location of a managed fleet is added NEW, got {got:?} ({created})"
    );

    // "During location creation, Amazon GameLift Servers updates each location's status as
    // instances are deployed there and prepared for game hosting": the change is owed by the
    // clock, so a later read observes it whether or not anybody called in between.
    let location_status = || async {
        let described = gamelift
            .ok(
                "DescribeFleetLocationAttributes",
                json!({"FleetId": &fleet_id, "Locations": [added]}),
            )
            .await;
        described["LocationAttributes"][0]["LocationState"]["Status"].clone()
    };
    poll_until(
        "the added location must become ACTIVE",
        location_status,
        |status| status == &json!("ACTIVE"),
    )
    .await;

    // "If successful, GameLift sets the location status to DELETING, and begins to shut down
    // existing server processes and terminate instances in each location being deleted."
    let deleted = gamelift
        .ok(
            "DeleteFleetLocations",
            json!({"FleetId": &fleet_id, "Locations": [added]}),
        )
        .await;
    let got = location_states(&deleted["LocationStates"]);
    assert_eq!(
        got,
        vec![(
            added.to_string(),
            "DELETING".to_string(),
            "DISABLED".to_string()
        )],
        "a deleted location of a managed fleet is reported DELETING, got {got:?} ({deleted})"
    );

    // And once the shutdown completes the location is no longer one of the fleet's, so the
    // read that names it is refused rather than answered with nothing.
    let filtered_refusal = || async {
        let (status, body) = gamelift
            .call(
                "DescribeFleetLocationAttributes",
                &json!({"FleetId": &fleet_id, "Locations": [added]}),
            )
            .await;
        json!({
            "Status": status,
            "Code": error_code(&body),
            "Message": error_message(&body),
        })
    };
    let refused = poll_until(
        "the deleted location must stop being a location of the fleet",
        filtered_refusal,
        |answered| answered["Status"] == json!(400),
    )
    .await;
    assert_eq!(
        refused,
        json!({
            "Status": 400,
            "Code": "NotFoundException",
            "Message": format!("Fleet {fleet_id} is not present in location {added}"),
        }),
        "the released location must be refused as one the fleet does not have, got {refused}"
    );
    // The fleet's home Region is untouched by the location it lost.
    let described = gamelift
        .ok(
            "DescribeFleetLocationAttributes",
            json!({"FleetId": &fleet_id}),
        )
        .await;
    let reported = reported_locations(&described);
    assert_eq!(
        reported,
        Vec::<String>::new(),
        "the fleet has no remote location left, got {reported:?} ({described})"
    );
    let home = gamelift
        .ok("DescribeFleetAttributes", json!({"FleetIds": [&fleet_id]}))
        .await;
    assert_eq!(
        home["FleetAttributes"][0]["Status"],
        json!("ACTIVE"),
        "the fleet itself must be untouched by the location it lost, got {home}"
    );
}

/// `PlayerGatewayStatus` is "the current status of player gateway in this location for this
/// fleet": every location of a fleet carries it, and whether player gateway is available
/// there follows from the `PlayerGatewayMode` the fleet was created with.
///
/// The rows are every value the mode declares (`smithy_query shape=PlayerGatewayMode`:
/// DISABLED | ENABLED | REQUIRED) plus a request that names none, and each is read back from
/// the fleet's home Region, from a remote location its create recorded, and from one added
/// afterwards — so the member is reported the same way wherever a location comes from.
#[tokio::test]
async fn every_fleet_location_reports_whether_player_gateway_is_available_there() {
    struct Case {
        label: &'static str,
        /// The `PlayerGatewayMode` the create names, or `None` for a create that names none.
        mode: Option<&'static str>,
        expected: &'static str,
    }
    let cases = [
        Case {
            label: "no mode named, so the default the service decides",
            mode: None,
            expected: "DISABLED",
        },
        Case {
            label: "the mode named DISABLED",
            mode: Some("DISABLED"),
            expected: "DISABLED",
        },
        Case {
            label: "the mode named ENABLED",
            mode: Some("ENABLED"),
            expected: "ENABLED",
        },
        Case {
            label: "the mode named REQUIRED",
            mode: Some("REQUIRED"),
            expected: "ENABLED",
        },
    ];

    for case in &cases {
        let label = case.label;
        let gamelift = GameLift::new();
        let created_with = "custom-gateway-held";
        let added_later = "custom-gateway-added";
        let mut request = anywhere_fleet("player-gateway", &[created_with]);
        if let Some(mode) = case.mode {
            request["PlayerGatewayMode"] = json!(mode);
        }
        let created = gamelift.ok("CreateFleet", request).await;
        let fleet_id = created["FleetAttributes"]["FleetId"]
            .as_str()
            .expect("CreateFleet must report a FleetId")
            .to_string();

        // The create's own `LocationStates` "includes an entry for the fleet's home Region",
        // so both of this fleet's locations carry the member.
        let got = location_states(&created["LocationStates"]);
        let expected: Vec<(String, String, String)> = [REGION, created_with]
            .iter()
            .map(|location| {
                (
                    (*location).to_string(),
                    "ACTIVE".to_string(),
                    case.expected.to_string(),
                )
            })
            .collect();
        assert_eq!(
            got, expected,
            "case {label:?}: expected {expected:?} from the create, got {got:?} ({created})"
        );

        // A location added afterwards carries the same reading, and so does every read of it.
        let added = gamelift
            .ok(
                "CreateFleetLocations",
                json!({"FleetId": &fleet_id, "Locations": [{"Location": added_later}]}),
            )
            .await;
        let got = location_states(&added["LocationStates"]);
        assert_eq!(
            got,
            vec![(
                added_later.to_string(),
                "ACTIVE".to_string(),
                case.expected.to_string()
            )],
            "case {label:?}: expected the added location to report {:?}, got {got:?} ({added})",
            case.expected
        );
        let described = gamelift
            .ok(
                "DescribeFleetLocationAttributes",
                json!({"FleetId": &fleet_id}),
            )
            .await;
        let reported: Vec<(String, String)> = described["LocationAttributes"]
            .as_array()
            .map(|attributes| {
                attributes
                    .iter()
                    .map(|entry| {
                        let state = &entry["LocationState"];
                        (
                            state["Location"].as_str().unwrap_or_default().to_string(),
                            state["PlayerGatewayStatus"]
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let expected: Vec<(String, String)> = [created_with, added_later]
            .iter()
            .map(|location| ((*location).to_string(), case.expected.to_string()))
            .collect();
        assert_eq!(
            reported, expected,
            "case {label:?}: expected {expected:?} from the read, got {reported:?} ({described})"
        );
    }
}
