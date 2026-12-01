// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH refusal an ARN that names no record takes, operation by
//! operation.
//!
//! The rule under test: an ARN OF THE REGION a request was addressed to that names no
//! record of this service is refused by the refusal that OPERATION states — the
//! missing-resource refusal naming the kind of resource it resolves, and the operation's OWN
//! gate refusal where that gate is asked before any existence lookup, because one gate
//! refusal covers every ARN the operation cannot act on and splitting it would tell the
//! cases apart. Nothing is read and nothing is written either way.
//!
//! An ARN of ANOTHER region is a different condition: it identifies no resource at this
//! endpoint at all, which this service answers the one way for every operation — the
//! sibling `region_scope_is_an_arn_validation_fault` pins that answer, and
//! `regional_single_resource_scope` the scope it follows from. This suite is the other side
//! of that line: what an operation states when the ARN really is one of its own region's.
//!
//! Every case drives a real `POST /` awsJson1_0 request through the `MultiServiceRouter` —
//! the harness of `gateway_lifecycle` — so what is asserted is the wire behaviour, and the
//! Region a request carries is the one its SigV4 credential scope names.
//!
//! The table below spans the class the rule generalises over: reads, writes, deletes and
//! the tagging operations, over all three resource kinds this service names, crossed with
//! the Regions a request is addressed to — plus the two operations whose own gate answers
//! first, which is the carve-out the rule has to state.

use serde_json::{json, Value};

use crate::gateway_lifecycle::{build_engine, build_router, call_in_region, Reply, REGION};
use crate::gateway_server_association::message_of;
use crate::hypervisor_configuration_test::store_snapshot;

/// The regions every call below is addressed to, and why each is a row: the rule is about
/// the refusal an operation states, so the rows differ in the region the request names its
/// own records in — including the one an unsigned request falls back to.
const REGIONS: [(&str, &str); 3] = [
    ("the region the sibling suites sign for", REGION),
    ("another continent's region", "eu-central-1"),
    ("the region an unsigned request falls back to", "us-east-1"),
];

/// The client tag an untagging call names, so the request is well formed whatever the ARN
/// resolves to.
const TAG_KEY: &str = "env";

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

/// ARNs of one region that NOTHING was ever created under: well formed enough to reach a
/// handler and of the very region the request is addressed to, so the only thing left for
/// the handler to refuse is that the ARN names no record.
#[derive(Debug, Clone)]
struct Arns {
    gateway: String,
    hypervisor: String,
    machine: String,
    /// The host a configuration test names instead of an ARN — one no record of this
    /// service is configured for.
    host: String,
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

fn absent_arns(region: &str) -> Arns {
    Arns {
        gateway: arn_in(region, "gateway", "bgw-0000000000000921"),
        hypervisor: arn_in(region, "hypervisor", "hv-0000000000000921"),
        machine: arn_in(region, "vm", "vm-0000000000000921"),
        host: "203.0.113.91".to_string(),
    }
}

/// One operation under test, the request body naming the resources of `arns`, and the
/// refusal that operation states for an ARN of its own region it cannot act on.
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
                json!({ "GatewayArn": arns.gateway, "GatewayDisplayName": "renamed-nowhere" })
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
                    "Tags": [{ "Key": TAG_KEY, "Value": "written-nowhere" }],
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
        // answers, so an ARN naming no record takes that one refusal and not a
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

/// RULE: an ARN of the region a request was addressed to that names no record takes exactly
/// the refusal its own operation states — the missing resource the ARN names where the
/// operation resolves it, and the gate's own refusal where that gate is asked first — and
/// nothing is read or written.
#[tokio::test]
async fn an_arn_naming_no_record_takes_the_refusal_its_own_operation_states() {
    let engine = build_engine();
    let router = build_router(&engine);
    let before = store_snapshot(&engine);

    for row in rows() {
        for (region_case, region) in REGIONS {
            let refused = refusal_of(
                &call_in_region(&router, region, row.operation, &(row.body)(&absent_arns(region)))
                    .await,
            );
            assert_eq!(
                refused,
                expected_refusal(row.expected),
                "case {} on a {} of {region} ({region_case}) naming no record: the refusal \
                 must be the one this operation states, got {refused:?}",
                row.operation,
                row.resource
            );
        }
    }

    let after = store_snapshot(&engine);
    assert_eq!(
        after, before,
        "a refused call must leave the store as it was, got {after} against {before}"
    );
}

/// One gated operation: the case, the operation, the body naming nothing, and the gate
/// refusal it states.
type GatedRow = (&'static str, &'static str, fn(&Arns) -> Value, Expected);

/// RULE (its carve-out half): the two operations whose own gate is asked BEFORE any
/// existence lookup answer an ARN naming no record through that gate — never with a
/// missing-resource refusal, which would reveal whether the ARN named a record at all.
#[tokio::test]
async fn a_gated_operation_answers_an_unresolvable_arn_through_its_own_gate() {
    let engine = build_engine();
    let router = build_router(&engine);
    let before = store_snapshot(&engine);

    // (case, operation, the body naming nothing, that operation's gate refusal)
    let gated: [GatedRow; 2] = [
        (
            "a metadata sync of a hypervisor this service holds no record of",
            "StartVirtualMachinesMetadataSync",
            |arns| json!({ "HypervisorArn": arns.hypervisor }),
            MAPPINGS_NOT_CONFIGURED,
        ),
        (
            "a configuration test naming a gateway this service holds no record of",
            "TestHypervisorConfiguration",
            |arns| json!({ "GatewayArn": arns.gateway, "Host": arns.host }),
            INVALID_REQUEST,
        ),
    ];

    for (case, operation, body, expected) in &gated {
        for (region_case, region) in REGIONS {
            let refused = refusal_of(
                &call_in_region(&router, region, operation, &body(&absent_arns(region))).await,
            );
            assert_eq!(
                refused,
                expected_refusal(*expected),
                "case {case:?} addressed to {region} ({region_case}): the gate's own refusal \
                 must answer, got {refused:?}"
            );
            assert_ne!(
                refused.shape.as_deref(),
                Some("ResourceNotFoundException"),
                "case {case:?} addressed to {region} ({region_case}): the gate refusal must \
                 not become a missing-resource refusal, got {refused:?}"
            );
        }
    }

    let after = store_snapshot(&engine);
    assert_eq!(
        after, before,
        "a gate refusal must leave the store as it was, got {after} against {before}"
    );
}
