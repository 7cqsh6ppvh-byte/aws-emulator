// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH refusal an out-of-region ARN takes, operation by operation.
//!
//! The rule under test: an operation that resolves a single ARN reaches only the records of
//! the Region its request was addressed to, so an ARN of another Region names no resource
//! that endpoint holds and takes exactly the refusal that SAME operation states for an ARN
//! naming no record at all — the missing-resource refusal where the operation resolves the
//! ARN, and the operation's OWN gate refusal where that gate is asked before any
//! existence lookup, because one gate refusal covers every ARN the operation cannot act on
//! and splitting it would tell the cases apart. Nothing is read and nothing is written
//! either way.
//!
//! The sibling `regional_single_resource_scope` pins the EQUALITY — a cross-Region call is
//! answered exactly as a call naming nothing is — over every single-ARN operation; this
//! suite pins the ANSWER each class of operation states, so the two gated operations
//! (`StartVirtualMachinesMetadataSync`'s property-mappings precondition and
//! `TestHypervisorConfiguration`'s invalid-request refusal) cannot drift into a
//! missing-resource refusal that reveals whether the ARN named a record of another Region.
//!
//! Every case drives a real `POST /` awsJson1_0 request through the `MultiServiceRouter` —
//! the harness of `gateway_lifecycle` — so what is asserted is the wire behaviour, and the
//! Region a request carries is the one its SigV4 credential scope names.
//!
//! The table below spans the class the rule generalises over: reads, writes, deletes and
//! the tagging operations, over all three resource kinds this service names, crossed with
//! Regions differing in whether they hold records of their own — plus the two operations
//! whose own gate answers first, which is the carve-out the rule has to state.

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

/// The second region the fixture seeds records in.
const NEIGHBOUR: &str = "eu-central-1";

/// One refusal as a client reads it: the HTTP status, the awsJson error shape, the
/// `ErrorCode` member of that shape and the whole sentence.
type Expected = (u16, &'static str, &'static str, &'static str);

/// The refusal this service states for a gateway ARN it holds no gateway under —
/// `ResourceNotFoundException` at 400 with `ErrorCode` `GatewayNotFound`
/// (`src/state.rs`'s `GATEWAY_NOT_FOUND`, the sentence `fixed_refusal_sentences` pins).
/// Written out rather than read off the crate, so what is asserted does not depend on the
/// code under test.
const MISSING_GATEWAY: Expected = (
    400,
    "ResourceNotFoundException",
    "GatewayNotFound",
    "The specified gateway was not found.",
);

/// The same, for a hypervisor ARN naming no hypervisor (`HYPERVISOR_NOT_FOUND`).
const MISSING_HYPERVISOR: Expected = (
    400,
    "ResourceNotFoundException",
    "HypervisorNotFound",
    "The hypervisor is not found.",
);

/// The same, for a virtual-machine ARN naming no machine (`VIRTUAL_MACHINE_NOT_FOUND`).
const MISSING_MACHINE: Expected = (
    400,
    "ResourceNotFoundException",
    "VirtualMachineNotFound",
    "The virtual machine is not found.",
);

/// The CARVE-OUT refusal of `StartVirtualMachinesMetadataSync`: its property-mappings
/// precondition, asked before any existence lookup — `AccessDeniedException` at 400 with
/// `ErrorCode` `MappingsNotConfigured` (`MAPPINGS_NOT_CONFIGURED`, no trailing period).
const MAPPINGS_NOT_CONFIGURED: Expected = (
    400,
    "AccessDeniedException",
    "MappingsNotConfigured",
    "HypervisorPropertyMappings is not configured for the Hypervisor",
);

/// The CARVE-OUT refusal of `TestHypervisorConfiguration`: the whole request is the
/// configuration under test, so an unresolvable `GatewayArn` makes the REQUEST invalid —
/// `ValidationException` at 400 with `ErrorCode` `InvalidParameter` (`INVALID_PARAMETER`).
const INVALID_REQUEST: Expected = (
    400,
    "ValidationException",
    "InvalidParameter",
    "The specified request contains invalid parameters.",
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

/// One operation under test, the request body naming the resources of `arns`, and the
/// refusal that operation states for an ARN it cannot act on.
///
/// Every other modelled constraint on the body is satisfied, so the only thing left for a
/// handler to decide is whether it resolves the ARN at all.
struct Row {
    /// The resource kind the ARN member names, for the assertion text.
    resource: &'static str,
    operation: &'static str,
    body: fn(&Arns) -> Value,
    expected: Expected,
}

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

/// Every operation of this service that resolves a single ARN, paired with the refusal it
/// states — the three missing-resource refusals for the operations that resolve the ARN,
/// and each gated operation's own.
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
            expected: MISSING_GATEWAY,
        },
        Row {
            resource: "gateway",
            operation: "DeleteGateway",
            body: |arns| json!({ "GatewayArn": arns.gateway }),
            expected: MISSING_GATEWAY,
        },
        Row {
            resource: "gateway",
            operation: "UpdateGatewayInformation",
            body: |arns| {
                json!({ "GatewayArn": arns.gateway, "GatewayDisplayName": "renamed-elsewhere" })
            },
            expected: MISSING_GATEWAY,
        },
        Row {
            resource: "gateway",
            operation: "UpdateGatewaySoftwareNow",
            body: |arns| json!({ "GatewayArn": arns.gateway }),
            expected: MISSING_GATEWAY,
        },
        Row {
            resource: "gateway",
            operation: "PutMaintenanceStartTime",
            body: |arns| json!({ "GatewayArn": arns.gateway, "HourOfDay": 3, "MinuteOfHour": 30 }),
            expected: MISSING_GATEWAY,
        },
        Row {
            resource: "gateway",
            operation: "GetBandwidthRateLimitSchedule",
            body: |arns| json!({ "GatewayArn": arns.gateway }),
            expected: MISSING_GATEWAY,
        },
        Row {
            resource: "gateway",
            operation: "AssociateGatewayToServer",
            body: |arns| json!({ "GatewayArn": arns.gateway, "ServerArn": arns.hypervisor }),
            expected: MISSING_GATEWAY,
        },
        Row {
            resource: "gateway",
            operation: "DisassociateGatewayFromServer",
            body: |arns| json!({ "GatewayArn": arns.gateway }),
            expected: MISSING_GATEWAY,
        },
        Row {
            resource: "gateway",
            operation: "UntagResource",
            body: |arns| json!({ "ResourceARN": arns.gateway, "TagKeys": [TAG_KEY] }),
            expected: MISSING_GATEWAY,
        },
        Row {
            resource: "hypervisor",
            operation: "GetHypervisor",
            body: |arns| json!({ "HypervisorArn": arns.hypervisor }),
            expected: MISSING_HYPERVISOR,
        },
        Row {
            resource: "hypervisor",
            operation: "UpdateHypervisor",
            body: |arns| json!({ "HypervisorArn": arns.hypervisor, "Name": "renamed" }),
            expected: MISSING_HYPERVISOR,
        },
        Row {
            resource: "hypervisor",
            operation: "DeleteHypervisor",
            body: |arns| json!({ "HypervisorArn": arns.hypervisor }),
            expected: MISSING_HYPERVISOR,
        },
        Row {
            resource: "hypervisor",
            operation: "GetHypervisorPropertyMappings",
            body: |arns| json!({ "HypervisorArn": arns.hypervisor }),
            expected: MISSING_HYPERVISOR,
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
            expected: MISSING_HYPERVISOR,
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
            expected: MISSING_HYPERVISOR,
        },
        Row {
            resource: "virtual machine",
            operation: "GetVirtualMachine",
            body: |arns| json!({ "ResourceArn": arns.machine }),
            expected: MISSING_MACHINE,
        },
        Row {
            resource: "virtual machine",
            operation: "ListTagsForResource",
            body: |arns| json!({ "ResourceArn": arns.machine }),
            expected: MISSING_MACHINE,
        },
        // The two carve-outs: the gate each one asks BEFORE any existence lookup is what
        // answers, so the out-of-region ARN takes that one refusal and not a
        // missing-resource one.
        Row {
            resource: "hypervisor",
            operation: "StartVirtualMachinesMetadataSync",
            body: |arns| json!({ "HypervisorArn": arns.hypervisor }),
            expected: MAPPINGS_NOT_CONFIGURED,
        },
        Row {
            resource: "gateway",
            operation: "TestHypervisorConfiguration",
            body: |arns| json!({ "GatewayArn": arns.gateway, "Host": arns.host }),
            expected: INVALID_REQUEST,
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

/// ARNs of `region` that NOTHING was ever created under — the comparison every cross-region
/// answer is held against: well formed enough to reach a handler, so the only thing left
/// for it to refuse is that the ARN names no record.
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
    seed_region(&engine, &router, NEIGHBOUR, NEIGHBOUR_HOST).await;
    Fixture {
        engine,
        router,
        owner,
    }
}

/// RULE: an ARN of another Region takes exactly the refusal its own operation states for an
/// ARN naming no record at all — the missing resource the ARN names where the operation
/// resolves it, and the gate's own refusal where that gate is asked first — and nothing is
/// read or written.
#[tokio::test]
async fn an_out_of_region_arn_takes_the_refusal_its_own_operation_states() {
    let fixture = fixture().await;
    let before = store_snapshot(&fixture.engine);

    for row in rows() {
        for (region_case, region) in OTHER_REGIONS {
            let crossed = refusal_of(
                &call_in_region(
                    &fixture.router,
                    region,
                    row.operation,
                    &(row.body)(&fixture.owner),
                )
                .await,
            );
            assert_eq!(
                crossed,
                expected_refusal(row.expected),
                "case {} on a {} of {OWNER} signed for {region} ({region_case}): the refusal \
                 must be the one this operation states, got {crossed:?}",
                row.operation,
                row.resource
            );

            // ... and it is the SAME answer that operation gives an ARN of the Region it was
            // addressed to that names nothing at all, so no part of it tells a record of
            // another Region from no record.
            let absent = refusal_of(
                &call_in_region(
                    &fixture.router,
                    region,
                    row.operation,
                    &(row.body)(&absent_arns(region)),
                )
                .await,
            );
            assert_eq!(
                absent, crossed,
                "case {} in {region} ({region_case}): an ARN naming no record must take the \
                 very same refusal, got {absent:?} against {crossed:?}",
                row.operation
            );
        }
    }

    let after = store_snapshot(&fixture.engine);
    assert_eq!(
        after, before,
        "a call another region's endpoint refused must leave the store as it was, got \
         {after} against {before}"
    );
}

/// RULE (its carve-out half): the two operations whose own gate is asked BEFORE any
/// existence lookup answer an out-of-region ARN through that gate — never with a
/// missing-resource refusal, which would reveal that the ARN named a record of another
/// Region — while the Region that owns the records serves the very same request.
#[tokio::test]
async fn a_gated_operation_answers_an_out_of_region_arn_through_its_own_gate() {
    let fixture = fixture().await;
    let before = store_snapshot(&fixture.engine);

    // (case, operation, the body naming the owner's records, that operation's gate refusal)
    let gated: [(&str, &str, Value, Expected); 2] = [
        (
            "a metadata sync of a hypervisor of another region, whose mappings ARE configured \
             where it lives",
            "StartVirtualMachinesMetadataSync",
            json!({ "HypervisorArn": fixture.owner.hypervisor }),
            MAPPINGS_NOT_CONFIGURED,
        ),
        (
            "a configuration test naming a gateway of another region",
            "TestHypervisorConfiguration",
            json!({ "GatewayArn": fixture.owner.gateway, "Host": fixture.owner.host }),
            INVALID_REQUEST,
        ),
    ];

    for (case, operation, body, expected) in &gated {
        for (region_case, region) in OTHER_REGIONS {
            let refused =
                refusal_of(&call_in_region(&fixture.router, region, operation, body).await);
            assert_eq!(
                refused,
                expected_refusal(*expected),
                "case {case:?} signed for {region} ({region_case}): the gate's own refusal \
                 must answer, got {refused:?}"
            );
            assert_ne!(
                refused.shape.as_deref(),
                Some("ResourceNotFoundException"),
                "case {case:?} signed for {region} ({region_case}): the gate refusal must not \
                 become a missing-resource refusal, got {refused:?}"
            );
        }
    }

    let after = store_snapshot(&fixture.engine);
    assert_eq!(
        after, before,
        "a gate refusal must leave the store as it was, got {after} against {before}"
    );

    // The Region that OWNS the records serves both requests, so what the gate refusals
    // above answered is the Region the call was addressed to and not the request itself.
    for (case, operation, body, _) in &gated {
        let owned = call_in_region(&fixture.router, OWNER, operation, body).await;
        assert_eq!(
            owned.status, 200,
            "case {case:?}: {OWNER} must serve the very same request, got {} {:?}",
            owned.status, owned.body
        );
    }
}
