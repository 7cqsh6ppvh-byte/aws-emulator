// SPDX-License-Identifier: CC0-1.0

//! `UpdateGateway`: what an accepted update WRITES onto the gateway, and the lifecycle a client
//! polls for afterwards — driven end to end over HTTP.
//!
//! The rules under test:
//!
//! 1. An update writes every member it names onto the stored gateway and leaves every member it
//!    does not exactly as it was, so a read after the update reports the gateway the caller
//!    asked for — including the network configuration the CREATE resolved, which an update
//!    naming neither of its members must not lose.
//! 2. "UpdateGateway is an asynchronous operation ... the gateway reports a status of
//!    UPDATE_IN_PROGRESS until the update completes": the call answers `UPDATE_IN_PROGRESS`
//!    (`UpdateGatewayResponse$status`: "After a successful update request, the status is
//!    UPDATE_IN_PROGRESS"), and a `DescribeGateway` poll reaches the terminal `UPDATE_COMPLETE`
//!    the enum documents ("The update to the gateway completed successfully") — the transition
//!    the CLOCK owes, so the poll waits for the status rather than for a span.
//! 3. `accessType` is immutable — "The gateway derives this value from its scheme when you
//!    create the gateway, and the value is immutable" — and the update carries no scheme, so no
//!    update changes it; neither does an update change the instant the gateway was created.
//!
//! Every case goes through the shared wire harness in [`crate::ecs_wire`], the same front door
//! a client uses, so nothing reaches into the state struct and a response that is not computed
//! from persisted state cannot pass.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    ec2_element, ec2_form, emulator_with_ec2, ok, poll_until, string, ACCOUNT, SIGNED_REGION,
};
use crate::express_gateway_services::infrastructure_role;

/// `GatewayStatus` a create leaves — `CreateGateway`: "the gateway is returned with a status of
/// ACTIVE".
const ACTIVE: &str = "ACTIVE";

/// `GatewayStatus` an accepted update leaves the gateway in.
const UPDATE_IN_PROGRESS: &str = "UPDATE_IN_PROGRESS";

/// The terminal `GatewayStatus` of an applied update, which a client polls for.
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// The ARN a gateway of `name` carries, as a client builds one to address it by.
fn gateway_arn(name: &str) -> String {
    format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:gateway/{name}")
}

/// The gateway `reference` names, as `DescribeGateway` reports it.
async fn described(router: &MultiServiceRouter, reference: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeGateway",
        json!({ "gateway": reference }),
        case,
    )
    .await;
    body["gateway"].clone()
}

/// The `hostSharedAlb` configuration a gateway reports.
fn host_shared_alb(gateway: &Value, case: &str) -> Value {
    let configuration = gateway["configuration"]["hostSharedAlb"].clone();
    assert!(
        configuration.is_object(),
        "case {case:?}: expected a hostSharedAlb configuration, got {gateway}"
    );
    configuration
}

/// The gateway once its update has been applied: the CLOCK owes that transition, so this waits
/// for the terminal status the enum documents rather than for a span.
async fn poll_update_complete(
    router: &MultiServiceRouter,
    reference: &str,
    case: &str,
) -> Value {
    poll_until(
        case,
        &format!("the gateway to reach {UPDATE_COMPLETE:?}"),
        || described(router, reference, case),
        |gateway| gateway["status"] == json!(UPDATE_COMPLETE),
    )
    .await
}

/// Every member of `expected` as `reported` carries it.
fn assert_members(reported: &Value, expected: &Value, what: &str, case: &str) {
    let expected = expected
        .as_object()
        .cloned()
        .unwrap_or_else(Map::new);
    for (member, value) in &expected {
        assert_eq!(
            &reported[member], value,
            "case {case:?}: expected {what} {member} to read {value}, got {reported}"
        );
    }
}

/// One row of the update table: what the update names, and what the gateway must report
/// afterwards.
struct UpdateRow {
    case: &'static str,
    name: &'static str,
    /// What the CREATE spelled, beside the members every create carries.
    created_with: Value,
    /// What the update names, beside the `gateway` it addresses.
    update: Value,
    /// The gateway members the update must have written.
    gateway_members: Value,
    /// The `hostSharedAlb` members it must have written.
    configuration_members: Value,
}

#[tokio::test]
async fn an_update_writes_what_it_names_and_settles_at_the_terminal_status() {
    // The rows differ along WHICH members the update names — the gateway's own setting, the
    // configuration of the load balancers it manages, the one mutable member of their network
    // configuration, the role and the tag propagation, and several at once — and along the form
    // the update addresses the gateway by.
    let rows = [
        UpdateRow {
            case: "deletion protection turned on",
            name: "edge",
            created_with: json!({}),
            update: json!({ "deletionProtection": true }),
            gateway_members: json!({ "deletionProtection": true }),
            configuration_members: json!({}),
        },
        UpdateRow {
            case: "deletion protection cleared beside a load balancer count",
            name: "store_front-1",
            created_with: json!({ "maxAlbCount": 3 }),
            update: json!({
                "deletionProtection": false,
                "configuration": { "hostSharedAlb": { "maxAlbCount": 7 } },
            }),
            gateway_members: json!({ "deletionProtection": false }),
            configuration_members: json!({ "maxAlbCount": 7 }),
        },
        UpdateRow {
            case: "the configuration alone",
            name: "20261126",
            created_with: json!({ "httpDesync": "monitor" }),
            update: json!({
                "configuration": {
                    "hostSharedAlb": {
                        "httpDesync": "strictest",
                        "webACLArn": "arn:aws:wafv2:us-west-2:000000000000:regional/webacl/gw/2",
                    },
                },
            }),
            gateway_members: json!({}),
            configuration_members: json!({
                "httpDesync": "strictest",
                "webACLArn": "arn:aws:wafv2:us-west-2:000000000000:regional/webacl/gw/2",
            }),
        },
        UpdateRow {
            case: "the one mutable member of the network configuration",
            name: "group-gw",
            created_with: json!({
                "networkConfiguration": { "inboundSecurityGroup": "sg-0123456789abcdef0" },
            }),
            update: json!({
                "configuration": {
                    "hostSharedAlb": {
                        "networkConfiguration": {
                            "inboundSecurityGroup": "sg-0fedcba9876543210",
                        },
                    },
                },
            }),
            gateway_members: json!({}),
            configuration_members: json!({}),
        },
        UpdateRow {
            case: "the role and the tag propagation",
            name: "role-gw",
            created_with: json!({}),
            update: json!({
                "infrastructureRoleArn": format!("{}-two", infrastructure_role()),
                "propagateTags": "NONE",
            }),
            gateway_members: json!({
                "infrastructureRoleArn": format!("{}-two", infrastructure_role()),
                "propagateTags": "NONE",
            }),
            configuration_members: json!({}),
        },
    ];

    for row in rows {
        let case = row.case;
        let router = emulator_with_ec2();
        ok(
            &router,
            "CreateGateway",
            json!({
                "name": row.name,
                "infrastructureRoleArn": infrastructure_role(),
                "configuration": { "hostSharedAlb": row.created_with.clone() },
                "deletionProtection": false,
            }),
            case,
        )
        .await;

        // What the create left, so what the update must not change is checked against the
        // gateway as it was rather than against a value written here.
        let before = described(&router, row.name, case).await;
        assert_eq!(
            string(&before, "status", case),
            ACTIVE,
            "case {case:?}: expected the created gateway to be {ACTIVE}, got {before}"
        );
        let network_before = host_shared_alb(&before, case)["networkConfiguration"].clone();

        // The update is accepted and reports the gateway as still being changed, whichever of
        // the two documented forms addresses it.
        let mut request = row.update.clone();
        request["gateway"] = json!(gateway_arn(row.name));
        let answered = ok(&router, "UpdateGateway", request, case).await;
        assert_eq!(
            (
                string(&answered, "gatewayArn", case),
                string(&answered, "name", case),
                string(&answered, "status", case)
            ),
            (
                gateway_arn(row.name),
                row.name.to_string(),
                UPDATE_IN_PROGRESS.to_string()
            ),
            "case {case:?}: expected an accepted update to report the gateway in \
             {UPDATE_IN_PROGRESS}, got {answered}"
        );

        // And the CLOCK carries it to the terminal status a client waits for, with every member
        // the update named written.
        let settled = poll_update_complete(&router, row.name, case).await;
        assert_members(&settled, &row.gateway_members, "the gateway's", case);
        let configuration = host_shared_alb(&settled, case);
        assert_members(
            &configuration,
            &row.configuration_members,
            "the configuration's",
            case,
        );

        // The one mutable member of the network configuration is written where the update
        // named it, and the subnets and address family the CREATE resolved stand either way:
        // an update that names neither must not lose them.
        let network = configuration["networkConfiguration"].clone();
        let named_group = row.update["configuration"]["hostSharedAlb"]["networkConfiguration"]
            ["inboundSecurityGroup"]
            .clone();
        let expected_group = if named_group.is_string() {
            named_group
        } else {
            network_before["inboundSecurityGroup"].clone()
        };
        assert_eq!(
            network["inboundSecurityGroup"], expected_group,
            "case {case:?}: expected inboundSecurityGroup {expected_group}, got {network}"
        );
        assert_eq!(
            network["subnets"], network_before["subnets"],
            "case {case:?}: expected the subnets the create resolved to stand, got {network}"
        );
        assert_eq!(
            network["ipAddressType"], network_before["ipAddressType"],
            "case {case:?}: expected the address family the create resolved to stand, got \
             {network}"
        );

        // Nothing the update does not carry has changed: the derived access type, the gateway's
        // identity and the instant it was created.
        for member in ["accessType", "gatewayArn", "name", "createdAt"] {
            assert_eq!(
                settled[member], before[member],
                "case {case:?}: expected {member} to be left alone by the update, got {settled}"
            );
        }
        // And the gateway reports when it was last updated, which cannot precede its creation.
        let created_at = before["createdAt"].as_f64().unwrap_or_default();
        let updated_at = settled["updatedAt"].as_f64().unwrap_or_default();
        assert!(
            updated_at >= created_at,
            "case {case:?}: expected updatedAt at or after createdAt, got {settled}"
        );
    }
}

#[tokio::test]
async fn an_update_keeps_the_placement_the_create_named() {
    // The preservation half of rule 1, on a placement the TEST controls: the subnets a create
    // named are the account's own, created through Amazon EC2's own API, and an update that
    // names neither them nor the address family must leave both exactly as the create left
    // them — so the assertion compares a list against a list rather than absence against
    // absence.
    let case = "an update that names no network member";
    let router = emulator_with_ec2();
    let vpc = ec2_element(
        &ec2_form(&router, "CreateVpc", &[("CidrBlock", "10.9.0.0/16")], case).await,
        "vpcId",
        case,
    );
    let mut subnets = Vec::new();
    for block in ["10.9.1.0/24", "10.9.2.0/24"] {
        subnets.push(ec2_element(
            &ec2_form(
                &router,
                "CreateSubnet",
                &[
                    ("VpcId", &vpc),
                    ("CidrBlock", block),
                    ("AvailabilityZone", &format!("{SIGNED_REGION}a")),
                ],
                case,
            )
            .await,
            "subnetId",
            case,
        ));
    }

    let name = "placed-gw";
    ok(
        &router,
        "CreateGateway",
        json!({
            "name": name,
            "infrastructureRoleArn": infrastructure_role(),
            "configuration": {
                "hostSharedAlb": { "networkConfiguration": { "subnets": subnets.clone() } },
            },
            "deletionProtection": false,
        }),
        case,
    )
    .await;
    let before = host_shared_alb(&described(&router, name, case).await, case);
    assert_eq!(
        before["networkConfiguration"]["subnets"],
        json!(subnets),
        "case {case:?}: expected the create to have stored the subnets it named, got {before}"
    );

    ok(
        &router,
        "UpdateGateway",
        json!({
            "gateway": name,
            "deletionProtection": true,
            "configuration": { "hostSharedAlb": { "maxAlbCount": 4 } },
        }),
        case,
    )
    .await;
    let settled = poll_update_complete(&router, name, case).await;
    let after = host_shared_alb(&settled, case);
    assert_eq!(
        after["networkConfiguration"], before["networkConfiguration"],
        "case {case:?}: expected the whole network configuration to stand, got {after}"
    );
    assert_eq!(
        after["maxAlbCount"],
        json!(4),
        "case {case:?}: expected the update's load balancer count, got {after}"
    );
    assert_eq!(
        settled["deletionProtection"],
        json!(true),
        "case {case:?}: expected the update's deletion protection, got {settled}"
    );
}

#[tokio::test]
async fn an_update_that_names_nothing_but_the_gateway_leaves_every_member_as_it_was() {
    // The empty update is the boundary of rule 1: it writes nothing, so every member keeps its
    // value — and it is still an update, so the gateway still travels to the terminal status.
    let case = "an update naming nothing but the gateway";
    let router = emulator_with_ec2();
    let name = "edge";
    ok(
        &router,
        "CreateGateway",
        json!({
            "name": name,
            "infrastructureRoleArn": infrastructure_role(),
            "configuration": {
                "hostSharedAlb": { "scheme": "internal", "maxAlbCount": 2 },
            },
        }),
        case,
    )
    .await;
    let before = described(&router, name, case).await;

    ok(&router, "UpdateGateway", json!({ "gateway": name }), case).await;
    let settled = poll_update_complete(&router, name, case).await;

    assert_eq!(
        host_shared_alb(&settled, case),
        host_shared_alb(&before, case),
        "case {case:?}: expected the configuration to stand, got {settled}"
    );
    for member in [
        "deletionProtection",
        "propagateTags",
        "infrastructureRoleArn",
        "accessType",
        "resourceManagementType",
        "tags",
        "createdAt",
    ] {
        assert_eq!(
            settled[member], before[member],
            "case {case:?}: expected {member} to stand, got {settled}"
        );
    }
}
