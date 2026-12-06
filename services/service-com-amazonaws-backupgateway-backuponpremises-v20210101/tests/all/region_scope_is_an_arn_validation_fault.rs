// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHAT this service answers an ARN it can identify no resource by,
//! operation by operation.
//!
//! The rule under test: a resource of this service is regional and every ARN member names
//! one or more KINDS of resource, so an ARN whose region segment is not the one the request
//! was addressed to, and one whose resource type is not a kind that member names, identify
//! no resource at THAT endpoint — a fault in the resource IDENTIFIER, which every operation
//! taking one of these ARNs answers the ONE way: the service-common `ValidationException` at
//! HTTP 400 with `ErrorCode` `InvalidResourceARN` and the fixed sentence for the way the ARN
//! failed ("The resource does not belong to the region.", "The resource does not have the
//! expected type."). Both are decided from the request alone, so they are answered before
//! the ARN is resolved and before every precondition of the operation carrying it that is
//! judged against a stored record — never as a missing resource, a permissions failure or
//! an unmet precondition only the store could have judged. A request whose own BODY breaks
//! a rule of this service (a tag pair, a property mapping, a bandwidth schedule, a
//! maintenance window's day members) is refused for that body ahead of this gate, which the
//! `tag_rules_precede_the_resource_lookup` and `request_body_rules_precede_the_arn_gate`
//! suites pin; every row below therefore carries a body this service may persist.
//!
//! The sibling `regional_single_resource_scope` pins the SCOPE — a cross-Region call reaches
//! no record and changes nothing — over every single-ARN operation; this suite pins the
//! ANSWER, and that it is the same answer whichever operation, resource kind and refusal the
//! same request would otherwise have taken.
//!
//! Every case drives a real `POST /` awsJson1_0 request through the `MultiServiceRouter` —
//! the harness of `gateway_lifecycle` — so what is asserted is the wire behaviour, and the
//! Region a request carries is the one its SigV4 credential scope names.
//!
//! The table below spans the class the rule generalises over: reads, writes, deletes and the
//! tagging operations, over all three resource kinds this service names and both ARN members
//! of the operation that takes two, crossed with Regions differing in whether they hold
//! records of their own and with every other KIND an ARN can name — plus the two operations
//! whose own gate would otherwise answer first, where the contrast with the in-Region
//! refusal is what the rule turns on.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_backupgateway_backuponpremises_v20210101 as backup_gateway;

use backup_gateway::state::{service_state, VirtualMachineInventory};

use crate::gateway_lifecycle::{
    build_engine, build_router, call_in_region, create_body, issued_activation_key_for, Reply,
    REGION,
};
use crate::gateway_server_association::message_of;
use crate::hypervisor_configuration_test::store_snapshot;

/// The region whose records every cross-region call below names: the one the sibling suites
/// sign for.
const OWNER: &str = REGION;

/// The second region the fixture seeds records in.
const NEIGHBOUR: &str = "eu-central-1";

/// The `Host` each region's hypervisor is configured for, inside the modelled
/// `@length(min: 3, max: 128)` (`smithy_query(query="shape",shape="Host")`). One host per
/// region, so a host resolves a configuration in exactly one of them.
const OWNER_HOST: &str = "198.51.100.91";
const NEIGHBOUR_HOST: &str = "198.51.100.92";

/// The client tag every seeded record carries, so an untagging call has a key to remove.
const TAG_KEY: &str = "env";

/// The regions that did NOT mint the records under test, and why each is a row: the rows
/// differ in what the refusing region holds of its own.
const OTHER_REGIONS: [(&str, &str); 2] = [
    (
        "another continent's region, holding records of its own",
        NEIGHBOUR,
    ),
    ("a region holding no record at all", "ap-southeast-2"),
];

/// One refusal as a client reads it: the HTTP status, the awsJson error shape, the
/// `ErrorCode` member of that shape and the whole sentence.
type Expected = (u16, &'static str, &'static str, &'static str);

/// The ONE answer this service gives an ARN of another region: the common
/// `ValidationException` at 400 with `ErrorCode` `InvalidResourceARN` and the fixed
/// sentence AWS states for it. Written out rather than read off the crate, so what is
/// asserted does not depend on the code under test.
const OUT_OF_REGION: Expected = (
    400,
    "ValidationException",
    "InvalidResourceARN",
    "The resource does not belong to the region.",
);

/// The same answer for the other way an ARN can identify no resource of this endpoint: its
/// RESOURCE TYPE is not a kind the member that carried it names. One `ErrorCode` for the
/// one fault — the resource identifier — with the sentence for the way it failed.
const UNEXPECTED_TYPE: Expected = (
    400,
    "ValidationException",
    "InvalidResourceARN",
    "The resource does not have the expected type.",
);

/// The refusal `StartVirtualMachinesMetadataSync` states for a hypervisor of THIS region
/// whose property mappings were never put — `AccessDeniedException` at 400 with `ErrorCode`
/// `MappingsNotConfigured` (no trailing period), the answer a cross-region ARN must NOT
/// take.
const MAPPINGS_NOT_CONFIGURED: Expected = (
    400,
    "AccessDeniedException",
    "MappingsNotConfigured",
    "HypervisorPropertyMappings is not configured for the Hypervisor",
);

/// The refusal `TestHypervisorConfiguration` states for a `GatewayArn` of THIS region that
/// names no gateway — the whole request is the configuration under test, so it is an invalid
/// REQUEST: `ValidationException` at 400 with `ErrorCode` `InvalidParameter`.
const INVALID_REQUEST: Expected = (
    400,
    "ValidationException",
    "InvalidParameter",
    "The specified request contains invalid parameters.",
);

/// The missing-resource refusal this service states for a gateway ARN of THIS region it
/// holds no gateway under — `ResourceNotFoundException` at 400 with `ErrorCode`
/// `GatewayNotFound`.
const MISSING_GATEWAY: Expected = (
    400,
    "ResourceNotFoundException",
    "GatewayNotFound",
    "The specified gateway was not found.",
);

/// The resources of one region, as that region's endpoint minted them.
#[derive(Debug, Clone)]
struct Arns {
    gateway: String,
    hypervisor: String,
    machine: String,
    /// The host the hypervisor above is configured for — what a configuration test names
    /// instead of an ARN.
    host: String,
}

/// One operation under test, and the request body naming the resources of `arns`.
///
/// Every other modelled constraint on the body is satisfied, so the only thing left for a
/// handler to decide is the ARN.
struct Row {
    /// The resource kind the ARN member names, for the assertion text.
    resource: &'static str,
    operation: &'static str,
    body: fn(&Arns) -> Value,
}

/// The operations whose ONE ARN member takes any of the three kinds this service names —
/// the tagging operations' `ResourceARN` / `ResourceArn`. Another of the three is not
/// another kind to them, so only a resource type this service mints none of is.
const TAKES_ANY_KIND: [&str; 3] = ["TagResource", "UntagResource", "ListTagsForResource"];

/// An `IamRoleArn` of this account, inside the modelled pattern
/// `^arn:(aws|aws-cn|aws-us-gov):iam::([0-9]+):role/(\S+)$` with
/// `@length(min: 20, max: 2048)` (`smithy_query(query="shape",shape="IamRoleArn")`).
fn role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/backup-gateway-region-scope",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// One `VmwareToAwsTagMapping`, every member inside its modelled bounds
/// (`smithy_query(query="shape",shape="VmwareToAwsTagMapping")`).
fn property_mappings() -> Value {
    json!([{
        "VmwareCategory": "department",
        "VmwareTagName": "finance",
        "AwsTagKey": "Department",
        "AwsTagValue": "Finance",
    }])
}

/// Every operation of this service that takes one of its resource ARNs, over all three
/// resource kinds — including both ARN members of `AssociateGatewayToServer`, each crossed
/// with an ARN of the owner's region while the other end is a record the refusing region
/// really holds, so the row is about the member and not about the pair.
///
/// `TagResource` and `UntagResource` spell the member `ResourceARN` and
/// `ListTagsForResource` spells it `ResourceArn`, as this service's model does; the three
/// take any resource of this service in that one member, so each appears for a different
/// resource kind.
fn rows() -> Vec<Row> {
    vec![
        Row {
            resource: "gateway",
            operation: "GetGateway",
            body: |arns| json!({ "GatewayArn": arns.gateway }),
        },
        Row {
            resource: "gateway",
            operation: "DeleteGateway",
            body: |arns| json!({ "GatewayArn": arns.gateway }),
        },
        Row {
            resource: "gateway",
            operation: "UpdateGatewayInformation",
            body: |arns| {
                json!({ "GatewayArn": arns.gateway, "GatewayDisplayName": "renamed-elsewhere" })
            },
        },
        Row {
            resource: "gateway",
            operation: "UpdateGatewaySoftwareNow",
            body: |arns| json!({ "GatewayArn": arns.gateway }),
        },
        Row {
            resource: "gateway",
            operation: "PutMaintenanceStartTime",
            body: |arns| json!({ "GatewayArn": arns.gateway, "HourOfDay": 3, "MinuteOfHour": 30 }),
        },
        Row {
            resource: "gateway",
            operation: "GetBandwidthRateLimitSchedule",
            body: |arns| json!({ "GatewayArn": arns.gateway }),
        },
        Row {
            resource: "gateway",
            operation: "PutBandwidthRateLimitSchedule",
            body: |arns| {
                json!({
                    "GatewayArn": arns.gateway,
                    "BandwidthRateLimitIntervals": [{
                        "StartHourOfDay": 1,
                        "StartMinuteOfHour": 0,
                        "EndHourOfDay": 2,
                        "EndMinuteOfHour": 59,
                        "DaysOfWeek": [1],
                        "AverageUploadRateLimitInBitsPerSec": 102400,
                    }],
                })
            },
        },
        Row {
            resource: "gateway",
            operation: "DisassociateGatewayFromServer",
            body: |arns| json!({ "GatewayArn": arns.gateway }),
        },
        Row {
            resource: "gateway",
            operation: "UntagResource",
            body: |arns| json!({ "ResourceARN": arns.gateway, "TagKeys": [TAG_KEY] }),
        },
        Row {
            resource: "hypervisor",
            operation: "GetHypervisor",
            body: |arns| json!({ "HypervisorArn": arns.hypervisor }),
        },
        Row {
            resource: "hypervisor",
            operation: "UpdateHypervisor",
            body: |arns| json!({ "HypervisorArn": arns.hypervisor, "Name": "renamed" }),
        },
        Row {
            resource: "hypervisor",
            operation: "DeleteHypervisor",
            body: |arns| json!({ "HypervisorArn": arns.hypervisor }),
        },
        Row {
            resource: "hypervisor",
            operation: "GetHypervisorPropertyMappings",
            body: |arns| json!({ "HypervisorArn": arns.hypervisor }),
        },
        Row {
            resource: "hypervisor",
            operation: "PutHypervisorPropertyMappings",
            body: |arns| {
                json!({
                    "HypervisorArn": arns.hypervisor,
                    "IamRoleArn": role_arn(),
                    "VmwareToAwsTagMappings": property_mappings(),
                })
            },
        },
        Row {
            resource: "hypervisor",
            operation: "StartVirtualMachinesMetadataSync",
            body: |arns| json!({ "HypervisorArn": arns.hypervisor }),
        },
        Row {
            resource: "hypervisor",
            operation: "TagResource",
            body: |arns| {
                json!({
                    "ResourceARN": arns.hypervisor,
                    "Tags": [{ "Key": TAG_KEY, "Value": "written-elsewhere" }],
                })
            },
        },
        Row {
            resource: "virtual machine",
            operation: "GetVirtualMachine",
            body: |arns| json!({ "ResourceArn": arns.machine }),
        },
        Row {
            resource: "virtual machine",
            operation: "ListTagsForResource",
            body: |arns| json!({ "ResourceArn": arns.machine }),
        },
        Row {
            resource: "gateway",
            operation: "TestHypervisorConfiguration",
            body: |arns| json!({ "GatewayArn": arns.gateway, "Host": arns.host }),
        },
    ]
}

/// An ARN of this service in `region` naming `resource_type`/`id`, spelled out here rather
/// than taken from the crate so what is asserted does not depend on the code that mints
/// one: `arn:aws:backup-gateway:<region>:<account>:<type>/<id>`
/// (`smithy_query(query="shape",shape="GatewayArn")`).
fn arn_in(region: &str, resource_type: &str, id: &str) -> String {
    format!(
        "arn:aws:backup-gateway:{region}:{}:{resource_type}/{id}",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// ARNs of `region` that NOTHING was ever created under — well formed enough to reach a
/// handler, so the only thing left for it to refuse is that the ARN names no record of the
/// region it belongs to.
fn absent_arns(region: &str) -> Arns {
    Arns {
        gateway: arn_in(region, "gateway", "bgw-0000000000000921"),
        hypervisor: arn_in(region, "hypervisor", "hv-0000000000000921"),
        machine: arn_in(region, "vm", "vm-0000000000000921"),
        // A host no region of this fixture holds a configuration for, so a configuration
        // test naming it resolves no hypervisor either.
        host: "203.0.113.91".to_string(),
    }
}

/// What one refusal said, reduced to the parts a client branches on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Refusal {
    status: u16,
    /// The awsJson error discriminator, namespace stripped.
    shape: Option<String>,
    /// The `ErrorCode` member of the modelled error shape.
    error_code: Option<String>,
    message: String,
}

fn refusal_of(reply: &Reply) -> Refusal {
    Refusal {
        status: reply.status,
        shape: reply.code.clone(),
        error_code: reply.str_at("/ErrorCode").map(str::to_string),
        message: message_of(reply),
    }
}

fn expected_refusal(expected: Expected) -> Refusal {
    let (status, shape, error_code, message) = expected;
    Refusal {
        status,
        shape: Some(shape.to_string()),
        error_code: Some(error_code.to_string()),
        message: message.to_string(),
    }
}

/// One store, holding a full set of records in `OWNER` and another in `NEIGHBOUR`.
struct Fixture {
    engine: Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
    owner: Arns,
    neighbour: Arns,
}

/// One call that must be SERVED, and its reply.
async fn served(router: &MultiServiceRouter, region: &str, operation: &str, body: &Value) -> Reply {
    let reply = call_in_region(router, region, operation, body).await;
    assert_eq!(
        reply.status, 200,
        "seeding {region}: {operation} must answer 200, got {} {:?}",
        reply.status, reply.body
    );
    reply
}

/// Everything one region holds: a gateway, a hypervisor it is associated with, the property
/// mappings a metadata sync needs, one virtual machine of that hypervisor's inventory, and
/// a client tag on each of the three — so every row below names a record that really
/// exists, in the region that minted it.
async fn seed_region(
    engine: &Arc<engine::InMemoryEngine>,
    router: &MultiServiceRouter,
    region: &str,
    host: &str,
) -> Arns {
    let activation_key = issued_activation_key_for(router, region).await;
    let created = served(
        router,
        region,
        "CreateGateway",
        &create_body(&format!("gw-{region}"), &activation_key, &BTreeMap::new()),
    )
    .await;
    let gateway = created.gateway_arn().to_string();

    let imported = served(
        router,
        region,
        "ImportHypervisorConfiguration",
        &json!({ "Name": format!("hv-{region}"), "Host": host }),
    )
    .await;
    let hypervisor = imported
        .str_at("/HypervisorArn")
        .unwrap_or_else(|| panic!("no HypervisorArn in {:?}", imported.body))
        .to_string();

    served(
        router,
        region,
        "AssociateGatewayToServer",
        &json!({ "GatewayArn": gateway, "ServerArn": hypervisor }),
    )
    .await;
    served(
        router,
        region,
        "PutHypervisorPropertyMappings",
        &json!({
            "HypervisorArn": hypervisor,
            "IamRoleArn": role_arn(),
            "VmwareToAwsTagMappings": property_mappings(),
        }),
    )
    .await;

    // A virtual machine is not minted by any operation of this model: it reaches the
    // service as part of the inventory of the hypervisor it runs on — in that hypervisor's
    // own region — which is the channel `record_virtual_machine` stands for.
    let machine = {
        let state = service_state(&**engine).expect("the in-memory engine must expose this state");
        let mut store = state.lock();
        store
            .record_virtual_machine(
                region,
                &hypervisor,
                VirtualMachineInventory {
                    name: format!("vm-{region}"),
                    host_name: format!("vm-{region}"),
                    path: "/Datacenter/vm/0".to_string(),
                    last_backup_date: None,
                    vmware_tags: Vec::new(),
                },
                SystemTime::now(),
            )
            .unwrap_or_else(|| {
                panic!("the store must record a machine on the hypervisor imported in {region}")
            })
            .arn
    };

    for arn in [&gateway, &hypervisor, &machine] {
        served(
            router,
            region,
            "TagResource",
            &json!({ "ResourceARN": arn, "Tags": [{ "Key": TAG_KEY, "Value": "seeded" }] }),
        )
        .await;
    }

    Arns {
        gateway,
        hypervisor,
        machine,
        host: host.to_string(),
    }
}

async fn fixture() -> Fixture {
    let engine = build_engine();
    let router = build_router(&engine);
    let owner = seed_region(&engine, &router, OWNER, OWNER_HOST).await;
    let neighbour = seed_region(&engine, &router, NEIGHBOUR, NEIGHBOUR_HOST).await;
    Fixture {
        engine,
        router,
        owner,
        neighbour,
    }
}

/// RULE: an ARN of another Region is answered with the ONE invalid-resource-ARN refusal,
/// whichever operation took it, whichever resource kind it names and whether or not the
/// region it was sent to holds records of its own — and nothing is read or written.
#[tokio::test]
async fn an_out_of_region_arn_is_one_invalid_resource_arn_refusal() {
    let seeded = fixture().await;
    let before = store_snapshot(&seeded.engine);

    for row in rows() {
        for (region_case, region) in OTHER_REGIONS {
            let crossed = refusal_of(
                &call_in_region(
                    &seeded.router,
                    region,
                    row.operation,
                    &(row.body)(&seeded.owner),
                )
                .await,
            );
            assert_eq!(
                crossed,
                expected_refusal(OUT_OF_REGION),
                "case {} on a {} of {OWNER} signed for {region} ({region_case}): an ARN of \
                 another region must take this service's one invalid-resource-ARN refusal, \
                 got {crossed:?}",
                row.operation,
                row.resource
            );
        }
    }

    let after = store_snapshot(&seeded.engine);
    assert_eq!(
        after, before,
        "a call another region's endpoint refused must leave the store as it was, got \
         {after} against {before}"
    );

    // The Region that OWNS the records serves the very same requests, so what the refusals
    // above answered is the Region the call was addressed to and not the request itself.
    // Taken row by row on a fresh fixture, because several of these rows WRITE.
    for row in rows() {
        let owner = fixture().await;
        let owned = call_in_region(
            &owner.router,
            OWNER,
            row.operation,
            &(row.body)(&owner.owner),
        )
        .await;
        assert_eq!(
            owned.status, 200,
            "case {}: {OWNER} must serve the very same request, got {} {:?}",
            row.operation, owned.status, owned.body
        );
    }
}

/// RULE (the half that decides the FAULT CLASS): the region-scope answer is not the refusal
/// the same operation gives an ARN of its OWN Region that it cannot act on. Each row names
/// a condition the operation would otherwise report — a missing resource, its
/// property-mappings precondition, its invalid-request refusal — and the cross-Region call
/// takes the invalid-resource-ARN answer instead, while the in-Region call still takes that
/// condition's own.
#[tokio::test]
async fn the_region_fault_is_not_the_operations_own_refusal() {
    let fixture = fixture().await;
    let before = store_snapshot(&fixture.engine);

    // (case, operation, the body naming a record of OWNER, the body naming a record of the
    // region addressed, the refusal that in-region body takes)
    let rows: [(&str, &str, Value, Value, Expected); 4] = [
        (
            "a metadata sync of a hypervisor whose mappings are configured where it lives, \
             against a hypervisor of the region addressed that has none",
            "StartVirtualMachinesMetadataSync",
            json!({ "HypervisorArn": fixture.owner.hypervisor }),
            json!({ "HypervisorArn": absent_arns(NEIGHBOUR).hypervisor }),
            MAPPINGS_NOT_CONFIGURED,
        ),
        (
            "a configuration test naming a gateway of another region, against one of the \
             region addressed that names no gateway",
            "TestHypervisorConfiguration",
            json!({
                "GatewayArn": fixture.owner.gateway,
                "Host": fixture.neighbour.host,
            }),
            json!({
                "GatewayArn": absent_arns(NEIGHBOUR).gateway,
                "Host": fixture.neighbour.host,
            }),
            INVALID_REQUEST,
        ),
        (
            "a read of a gateway of another region, against one of the region addressed \
             that was never created",
            "GetGateway",
            json!({ "GatewayArn": fixture.owner.gateway }),
            json!({ "GatewayArn": absent_arns(NEIGHBOUR).gateway }),
            MISSING_GATEWAY,
        ),
        (
            "an association whose GatewayArn is of the region addressed and whose ServerArn \
             is of another, against one whose ServerArn names no hypervisor here",
            "AssociateGatewayToServer",
            json!({
                "GatewayArn": fixture.neighbour.gateway,
                "ServerArn": fixture.owner.hypervisor,
            }),
            json!({
                "GatewayArn": fixture.neighbour.gateway,
                "ServerArn": absent_arns(NEIGHBOUR).hypervisor,
            }),
            (
                400,
                "ResourceNotFoundException",
                "HypervisorNotFound",
                "The hypervisor is not found.",
            ),
        ),
    ];

    for (case, operation, crossing_body, in_region_body, in_region) in &rows {
        let crossed =
            refusal_of(&call_in_region(&fixture.router, NEIGHBOUR, operation, crossing_body).await);
        assert_eq!(
            crossed,
            expected_refusal(OUT_OF_REGION),
            "case {case:?}: the ARN of another region must take the invalid-resource-ARN \
             answer, got {crossed:?}"
        );

        let own = refusal_of(
            &call_in_region(&fixture.router, NEIGHBOUR, operation, in_region_body).await,
        );
        assert_eq!(
            own,
            expected_refusal(*in_region),
            "case {case:?}: an ARN of the region addressed must still take that \
             operation's own refusal, got {own:?}"
        );
        assert_ne!(
            crossed, own,
            "case {case:?}: the two conditions must not be answered alike, got {crossed:?}"
        );
    }

    let after = store_snapshot(&fixture.engine);
    assert_eq!(
        after, before,
        "a refused call must leave the store as it was, got {after} against {before}"
    );
}

/// RULE (the other half of the identifier): every ARN member of this service names one or
/// more KINDS of resource, so an ARN of this very region whose resource type is not one of
/// them identifies no resource that member can name — answered with the ONE
/// invalid-resource-ARN refusal, whichever operation took it and whichever kind the ARN
/// names instead, and nothing is read or written. The ARNs here are of records this
/// endpoint really holds, so the only thing left for a handler to refuse is their kind.
#[tokio::test]
async fn an_arn_of_another_kind_is_one_invalid_resource_arn_refusal() {
    let seeded = fixture().await;
    let before = store_snapshot(&seeded.engine);
    let owner = &seeded.owner;

    // Each set swaps the kinds around, so every member is handed an ARN of a kind it does
    // not name: the other kind this service mints beside it, a virtual machine, and a
    // resource type this service mints none of at all (which the modelled ARN pattern
    // accepts, since it admits any `[a-zA-Z-0-9]+` in that segment).
    let unminted = arn_in(OWNER, "appliance", "ap-0000000000000921");
    let sets: [(&str, Arns); 3] = [
        (
            "the other kind of resource this service names",
            Arns {
                gateway: owner.hypervisor.clone(),
                hypervisor: owner.gateway.clone(),
                machine: owner.gateway.clone(),
                host: owner.host.clone(),
            },
        ),
        (
            "a virtual machine this service really reports",
            Arns {
                gateway: owner.machine.clone(),
                hypervisor: owner.machine.clone(),
                machine: owner.hypervisor.clone(),
                host: owner.host.clone(),
            },
        ),
        (
            "a resource type this service mints none of",
            Arns {
                gateway: unminted.clone(),
                hypervisor: unminted.clone(),
                machine: unminted.clone(),
                host: owner.host.clone(),
            },
        ),
    ];

    for (set_case, arns) in &sets {
        for row in rows() {
            // Another of the three kinds is not another kind to a member that takes any of
            // them: for the tagging operations only the unminted type is a wrong kind.
            if TAKES_ANY_KIND.contains(&row.operation) && !arns.gateway.contains(":appliance/") {
                continue;
            }
            let refused = refusal_of(
                &call_in_region(&seeded.router, OWNER, row.operation, &(row.body)(arns)).await,
            );
            assert_eq!(
                refused,
                expected_refusal(UNEXPECTED_TYPE),
                "case {} on {set_case} where a {} is named: an ARN of another kind must take \
                 this service's one invalid-resource-ARN refusal, got {refused:?}",
                row.operation,
                row.resource
            );
        }
    }

    // Both ends of the operation that takes two ARNs, each crossed with the kind the OTHER
    // end names, while the end under test is a record this endpoint really holds.
    let both_ends: [(&str, Value); 2] = [
        (
            "the GatewayArn naming a hypervisor",
            json!({ "GatewayArn": owner.hypervisor, "ServerArn": owner.hypervisor }),
        ),
        (
            "the ServerArn naming a gateway",
            json!({ "GatewayArn": owner.gateway, "ServerArn": owner.gateway }),
        ),
    ];
    for (case, body) in &both_ends {
        let refused =
            refusal_of(&call_in_region(&seeded.router, OWNER, "AssociateGatewayToServer", body).await);
        assert_eq!(
            refused,
            expected_refusal(UNEXPECTED_TYPE),
            "case {case:?}: an ARN of another kind must take this service's one \
             invalid-resource-ARN refusal, got {refused:?}"
        );
    }

    let after = store_snapshot(&seeded.engine);
    assert_eq!(
        after, before,
        "a refused call must leave the store as it was, got {after} against {before}"
    );
}
