// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for ONE rule: this service's missing-resource refusal is built in ONE
//! place for every operation that can reach it — the modelled `ResourceNotFoundException`
//! carrying the `ErrorCode` and the sentence the KIND of missing resource states, answered
//! at the status this service overrides with where it states one and at the status the
//! error shape declares otherwise.
//!
//! The behaviour is not new: the branch used to be written out once per handler, and this
//! suite is what holds the handlers to one answer now that the branch is constructed in one
//! place. It drives EVERY operation that had a copy of it — one per handler file that
//! resolved a resource — so a handler that stopped calling the shared constructor, or a
//! constructor that lost the status decision, fails here rather than in whichever operation
//! happens to be read next.
//!
//! Every case drives a real `POST /` awsJson1_0 request through the `MultiServiceRouter`,
//! reusing the harness of `gateway_lifecycle`, so what is asserted is the wire behaviour.
//!
//! The rows span what the rule generalises over: how a well-formed ARN came to name nothing
//! (never created, created and deleted), the partition, the id, the resource-type segment it
//! spells — the segments this service names, which carry the `ErrorCode` and the overridden
//! status of the kind they name, and the ones it names none of, which identify no resource
//! of this endpoint at all and take the invalid-resource-ARN answer instead — and the
//! length, at
//! each published bound of the modelled `GatewayArn` (`@length(min: 50, max: 180)`,
//! `smithy_query(query="shape",shape="GatewayArn")`). The operations that name a missing
//! resource by something other than an ARN (a hypervisor named by HOST) and the one kind of
//! missing resource an ARN cannot name at all (a stored hypervisor's absent property
//! mappings) get a table each, so every arm the one constructor decides is driven through an
//! operation.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_backupgateway_backuponpremises_v20210101 as backup_gateway;

use backup_gateway::state::{
    GATEWAY_NOT_FOUND, GATEWAY_NOT_FOUND_MESSAGE, HYPERVISOR_NOT_FOUND,
    HYPERVISOR_NOT_FOUND_MESSAGE, MAPPINGS_NOT_FOUND, MAPPINGS_NOT_FOUND_MESSAGE,
    VIRTUAL_MACHINE_NOT_FOUND, VIRTUAL_MACHINE_NOT_FOUND_MESSAGE,
};

use crate::gateway_lifecycle::{
    build_engine, build_router, call, create, gateway_count, hypervisor_count, never_created_arn,
    Reply, REGION,
};
use crate::gateway_server_association::{arn_of, arn_of_length, import, message_of};

/// What one refusal said, reduced to the parts a client branches on — the three the one
/// constructor decides together.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Refusal {
    status: u16,
    /// The awsJson error discriminator, namespace stripped.
    shape: Option<String>,
    /// The `ErrorCode` member of the modelled error shape, absent for a refusal that states
    /// none.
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

/// The refusal for a kind of resource this service names: the modelled shape at the status
/// this service answers these refusals with, the `ErrorCode` naming the kind, and that
/// kind's fixed sentence.
fn named_kind(error_code: &str, message: &str) -> Refusal {
    Refusal {
        status: 400,
        shape: Some("ResourceNotFoundException".to_string()),
        error_code: Some(error_code.to_string()),
        message: message.to_string(),
    }
}

/// The status `ResourceNotFoundException`'s own `@httpError` declares
/// (`smithy_query(query="operation",operation="GetVirtualMachine")` lists the shape as
/// `httpError: 404`), which this service overrides with 400 for every kind of resource it
/// names — asserted here as the status no refusal of this suite carries.
const MODELLED_NOT_FOUND_STATUS: u16 = 404;

/// The sentence this service states for an ARN whose RESOURCE TYPE is not a kind the member
/// that carried it names. Written out rather than read off the crate, so what is asserted
/// does not depend on the code under test.
const UNEXPECTED_TYPE_MESSAGE: &str = "The resource does not have the expected type.";

/// The refusal for an ARN this endpoint can identify no resource by — one whose
/// resource-type segment is not a kind the member names: the common `ValidationException` at
/// 400 with `ErrorCode` `InvalidResourceARN` and the fixed sentence for an unexpected type,
/// which is answered before any record is looked for
/// (`region_scope_is_an_arn_validation_fault`).
fn invalid_resource_arn() -> Refusal {
    Refusal {
        status: 400,
        shape: Some("ValidationException".to_string()),
        error_code: Some("InvalidResourceARN".to_string()),
        message: UNEXPECTED_TYPE_MESSAGE.to_string(),
    }
}

/// What `arn` is refused with by an operation whose ARN member names `kinds`: the missing
/// resource OF THE KIND the ARN names where that kind is one of them, and the
/// invalid-resource-ARN answer where it is not — the ARN then identifies no resource that
/// member can name at all.
fn expected_for(arn: &str, kinds: &[&str]) -> Refusal {
    let named = kinds
        .iter()
        .find(|kind| arn.contains(&format!(":{kind}/")))
        .copied();
    match named {
        Some(GATEWAY_TYPE) => named_kind(GATEWAY_NOT_FOUND, GATEWAY_NOT_FOUND_MESSAGE),
        Some(HYPERVISOR_TYPE) => named_kind(HYPERVISOR_NOT_FOUND, HYPERVISOR_NOT_FOUND_MESSAGE),
        Some(VIRTUAL_MACHINE_TYPE) => {
            named_kind(VIRTUAL_MACHINE_NOT_FOUND, VIRTUAL_MACHINE_NOT_FOUND_MESSAGE)
        }
        _ => invalid_resource_arn(),
    }
}

/// The resource-type segments of this service's ARNs, as the model spells them — written out
/// here rather than read off the crate.
const GATEWAY_TYPE: &str = "gateway";
const HYPERVISOR_TYPE: &str = "hypervisor";
const VIRTUAL_MACHINE_TYPE: &str = "vm";

/// Every kind an ARN member that takes ANY resource of this service may name.
const EVERY_TYPE: &[&str] = &[GATEWAY_TYPE, HYPERVISOR_TYPE, VIRTUAL_MACHINE_TYPE];

/// An IAM role ARN the modelled `IamRoleArn` pattern accepts
/// (`smithy_query(query="operation",operation="PutHypervisorPropertyMappings")`), so a put
/// below is refused for the hypervisor it cannot resolve and not for its own members.
fn mappings_role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/backup-gateway-mappings",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// Every operation that resolves a GATEWAY on its own, each with a body that satisfies every
/// OTHER modelled constraint — so the only thing left for the handler to refuse is that the
/// ARN names no gateway.
///
/// `live_server` is a hypervisor this store really holds, so the association's gateway end is
/// the one end left to refuse.
fn gateway_resolving_requests(arn: &str, live_server: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("GetGateway", json!({ "GatewayArn": arn })),
        ("DeleteGateway", json!({ "GatewayArn": arn })),
        (
            "UpdateGatewayInformation",
            json!({ "GatewayArn": arn, "GatewayDisplayName": "renamed" }),
        ),
        ("UpdateGatewaySoftwareNow", json!({ "GatewayArn": arn })),
        (
            "PutMaintenanceStartTime",
            json!({ "GatewayArn": arn, "HourOfDay": 3, "MinuteOfHour": 30 }),
        ),
        (
            "PutBandwidthRateLimitSchedule",
            json!({ "GatewayArn": arn, "BandwidthRateLimitIntervals": [] }),
        ),
        ("GetBandwidthRateLimitSchedule", json!({ "GatewayArn": arn })),
        ("DisassociateGatewayFromServer", json!({ "GatewayArn": arn })),
        (
            "AssociateGatewayToServer",
            json!({ "GatewayArn": arn, "ServerArn": live_server }),
        ),
    ]
}

/// Every operation that resolves a HYPERVISOR by ARN, with `live_gateway` a gateway this
/// store really holds so the association's server end is the one end left to refuse.
fn hypervisor_resolving_requests(arn: &str, live_gateway: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("GetHypervisor", json!({ "HypervisorArn": arn })),
        (
            "UpdateHypervisor",
            json!({ "HypervisorArn": arn, "Name": "renamed" }),
        ),
        ("DeleteHypervisor", json!({ "HypervisorArn": arn })),
        (
            "GetHypervisorPropertyMappings",
            json!({ "HypervisorArn": arn }),
        ),
        (
            "PutHypervisorPropertyMappings",
            json!({
                "HypervisorArn": arn,
                "IamRoleArn": mappings_role_arn(),
                "VmwareToAwsTagMappings": [{
                    "VmwareCategory": "department",
                    "VmwareTagName": "finance",
                    "AwsTagKey": "Department",
                    "AwsTagValue": "Finance",
                }],
            }),
        ),
        (
            "AssociateGatewayToServer",
            json!({ "GatewayArn": live_gateway, "ServerArn": arn }),
        ),
    ]
}

/// The operations that take ANY resource of this service in one member, so the kind of
/// missing resource is read off the ARN rather than off what the operation resolves.
///
/// `TagResource` and `UntagResource` spell the member `ResourceARN` and `ListTagsForResource`
/// spells it `ResourceArn`, as this service's model does.
fn tagging_requests(arn: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "TagResource",
            json!({ "ResourceARN": arn, "Tags": [{ "Key": "env", "Value": "test" }] }),
        ),
        ("ListTagsForResource", json!({ "ResourceArn": arn })),
        (
            "UntagResource",
            json!({ "ResourceARN": arn, "TagKeys": ["env"] }),
        ),
    ]
}

/// One row of the table: a well-formed ARN this store holds no record under.
struct Row {
    case: &'static str,
    arn: String,
}

/// The operations whose ARN member names one or more kinds of resource, and which kinds
/// those are — what the refusal of an ARN is read off.
struct Group {
    /// What every operation of this group resolves, for the assertion message.
    resolves: &'static str,
    /// The resource-type segments this group's member names.
    kinds: &'static [&'static str],
    requests: Vec<(&'static str, Value)>,
}

/// The ARNs that name no record, each well formed under every modelled shape they are handed
/// to — `GatewayArn` (50..180), `ServerArn` (50..500) and `ResourceArn` (50..500) — so each
/// reaches a handler rather than the boundary validator.
async fn arns_naming_nothing(router: &MultiServiceRouter) -> Vec<Row> {
    // A gateway and a hypervisor this service really minted and then deleted: both ARNs were
    // served here, so a refusal of them cannot be about an ARN's shape.
    let deleted_gateway = create(router, "gw-one-constructor-deleted").await;
    let removed = call(
        router,
        "DeleteGateway",
        &json!({ "GatewayArn": deleted_gateway.clone() }),
    )
    .await;
    assert_eq!(
        removed.status, 200,
        "DeleteGateway must answer 200 before the ARN is reused as a missing one, got {} {:?}",
        removed.status, removed.body
    );

    let deleted_hypervisor = import(router, "hv-one-constructor-deleted", "198.51.100.71").await;
    let removed = call(
        router,
        "DeleteHypervisor",
        &json!({ "HypervisorArn": deleted_hypervisor.clone() }),
    )
    .await;
    assert_eq!(
        removed.status, 200,
        "DeleteHypervisor must answer 200 before the ARN is reused as a missing one, got {} {:?}",
        removed.status, removed.body
    );

    let at_minimum = arn_of_length(50);
    let at_maximum = arn_of_length(180);

    vec![
        Row {
            case: "a gateway that was never created",
            arn: never_created_arn(),
        },
        Row {
            case: "a gateway that was created and deleted",
            arn: deleted_gateway,
        },
        Row {
            case: "a hypervisor that was imported and deleted",
            arn: deleted_hypervisor,
        },
        Row {
            case: "another gateway id",
            arn: arn_of("gateway", "bgw-4444444444nonexistent"),
        },
        Row {
            case: "an ARN naming a virtual machine",
            arn: arn_of("vm", "vm-4444444444444444"),
        },
        Row {
            case: "the china partition",
            arn: format!(
                "arn:aws-cn:backup-gateway:{REGION}:{}:hypervisor/hv-0000000000000888",
                engine::EMULATOR_ACCOUNT_ID
            ),
        },
        Row {
            case: "the govcloud partition",
            arn: format!(
                "arn:aws-us-gov:backup-gateway:{REGION}:{}:hypervisor/hv-0000000000000777",
                engine::EMULATOR_ACCOUNT_ID
            ),
        },
        Row {
            // A resource-type segment this service names no resource type for — the
            // modelled minimum length is too short to spell one of the three — so no member
            // of this service can name a resource by it at all.
            case: "at the modelled 50-character minimum length",
            arn: at_minimum,
        },
        Row {
            case: "at the modelled 180-character maximum length",
            arn: at_maximum,
        },
    ]
}

/// The rule, over every operation that had a copy of the branch: whatever the operation and
/// whatever the ARN, the refusal is the one its kind of missing resource states — status,
/// `ErrorCode` member and sentence alike — and nothing is written.
#[tokio::test]
async fn every_operation_answers_the_refusal_its_kind_of_missing_resource_states() {
    let engine = build_engine();
    let router = build_router(&engine);

    // Records this store really holds, so each refusal below is about the end that was asked
    // for and not about an empty store.
    let live_gateway = create(&router, "gw-one-constructor-live").await;
    let live_server = import(&router, "hv-one-constructor-live", "198.51.100.70").await;

    let rows = arns_naming_nothing(&router).await;
    let gateways_held = gateway_count(&engine);
    let hypervisors_held = hypervisor_count(&engine);
    let mut exercised: BTreeSet<&'static str> = BTreeSet::new();

    for row in &rows {
        let case = row.case;
        let groups = vec![
            Group {
                resolves: "a gateway",
                kinds: &[GATEWAY_TYPE],
                requests: gateway_resolving_requests(&row.arn, &live_server),
            },
            Group {
                resolves: "a hypervisor",
                kinds: &[HYPERVISOR_TYPE],
                requests: hypervisor_resolving_requests(&row.arn, &live_gateway),
            },
            Group {
                resolves: "a virtual machine",
                kinds: &[VIRTUAL_MACHINE_TYPE],
                requests: vec![("GetVirtualMachine", json!({ "ResourceArn": &row.arn }))],
            },
            Group {
                resolves: "any resource of this service",
                kinds: EVERY_TYPE,
                requests: tagging_requests(&row.arn),
            },
        ];

        for Group {
            resolves,
            kinds,
            requests,
        } in groups
        {
            let expected = expected_for(&row.arn, kinds);
            let mut answers: Vec<(&'static str, Refusal)> = Vec::new();
            for (operation, body) in requests {
                let reply = call(&router, operation, &body).await;
                let answer = refusal_of(&reply);
                assert_eq!(
                    answer, expected,
                    "case {case:?}: {operation}, which resolves {resolves}, must answer \
                     {expected:?}, got {answer:?}"
                );
                assert_ne!(
                    answer.status, MODELLED_NOT_FOUND_STATUS,
                    "case {case:?}: {operation} must answer this service's own status for \
                     the condition, not the one the shape declares, got {answer:?}"
                );
                exercised.insert(operation);
                answers.push((operation, answer));
            }

            // Stated as the invariant too, so a status or wording that drifts in only SOME of
            // the operations fails here even if the expectation above were updated with it.
            let distinct: BTreeSet<&Refusal> = answers.iter().map(|(_, answer)| answer).collect();
            assert_eq!(
                distinct.len(),
                1,
                "case {case:?}: one condition must be answered one way by every operation \
                 that resolves {resolves}, got {distinct:?}"
            );
        }
    }

    // Nothing above wrote: the two records that exist still read back unchanged, and the
    // store holds exactly what it held before the refusals.
    let fetched = call(&router, "GetGateway", &json!({ "GatewayArn": live_gateway })).await;
    assert_eq!(
        (
            fetched.status,
            fetched.str_at("/Gateway/GatewayDisplayName"),
            fetched.str_at("/Gateway/HypervisorId").is_none()
        ),
        (200, Some("gw-one-constructor-live"), true),
        "the gateway that exists must be unchanged after the refusals, got {} {:?}",
        fetched.status,
        fetched.body
    );
    let read = call(
        &router,
        "GetHypervisor",
        &json!({ "HypervisorArn": live_server }),
    )
    .await;
    assert_eq!(
        (read.status, read.str_at("/Hypervisor/Name")),
        (200, Some("hv-one-constructor-live")),
        "the hypervisor that exists must be unchanged after the refusals, got {} {:?}",
        read.status,
        read.body
    );
    assert_eq!(
        (gateway_count(&engine), hypervisor_count(&engine)),
        (gateways_held, hypervisors_held),
        "case refusals: no refusal may add or remove a stored record"
    );

    // The census: every operation of this service that resolves a resource is driven above,
    // so the shared refusal is exercised through each of them and not through a sample.
    assert_eq!(
        exercised.len(),
        18,
        "every operation that resolves a resource by ARN must be driven, got {exercised:?}"
    );
}

/// Hosts no hypervisor of this region answers for, differing in the form a host takes: an
/// IPv4 address, a DNS name, and the published bounds of the modelled `Host`
/// (`@length(min: 3, max: 128)`,
/// `smithy_query(query="operation",operation="TestHypervisorConfiguration")`).
fn hosts_naming_no_hypervisor() -> Vec<(&'static str, String)> {
    vec![
        ("an IPv4 address", "203.0.113.200".to_string()),
        ("a DNS name", "vcenter.example.invalid".to_string()),
        ("at the modelled 3-character minimum", "a.b".to_string()),
        (
            "at the modelled 128-character maximum",
            format!("{}.invalid", "h".repeat(120)),
        ),
    ]
}

/// The same refusal where the missing hypervisor is named by its HOST and not by an ARN: the
/// operation that tests a configuration reads the kind, the code, the sentence and the status
/// off the same constructor, so it cannot answer the condition its own way, and its sentence
/// echoes no part of the request.
#[tokio::test]
async fn a_hypervisor_named_by_host_takes_the_same_refusal() {
    let engine = build_engine();
    let router = build_router(&engine);

    // The gateway must exist, or the configuration test is refused for the gateway before it
    // ever resolves a hypervisor.
    let gateway = create(&router, "gw-host-named-hypervisor").await;
    let held = hypervisor_count(&engine);

    let expected = named_kind(HYPERVISOR_NOT_FOUND, HYPERVISOR_NOT_FOUND_MESSAGE);
    for (case, host) in hosts_naming_no_hypervisor() {
        let refused = call(
            &router,
            "TestHypervisorConfiguration",
            &json!({ "GatewayArn": gateway, "Host": host }),
        )
        .await;
        let answer = refusal_of(&refused);
        assert_eq!(
            answer, expected,
            "case {case:?}: TestHypervisorConfiguration must answer {expected:?} for a host \
             no hypervisor answers for, got {answer:?}"
        );
        assert!(
            !answer.message.contains(host.as_str()),
            "case {case:?}: the refusal must not echo the host the request carried, got \
             {answer:?}"
        );
    }

    // And a host this service really holds a configuration for still passes, so the refusal
    // above is about the host that was asked for.
    let served = import(&router, "hv-host-named-live", "198.51.100.72").await;
    let passed = call(
        &router,
        "TestHypervisorConfiguration",
        &json!({ "GatewayArn": gateway, "Host": "198.51.100.72" }),
    )
    .await;
    assert_eq!(
        passed.status, 200,
        "a host this service holds a configuration for must still pass, got {} {:?}",
        passed.status, passed.body
    );
    assert_eq!(
        hypervisor_count(&engine),
        held + 1,
        "only the import may have added a record, for {served}"
    );
}

/// The one kind of missing resource no ARN can name: a hypervisor this store HOLDS that
/// carries no property mappings. It takes its own `ErrorCode` and sentence from the same
/// constructor, at the same overridden status — so hoisting the branch did not flatten the
/// two conditions one operation can reach onto one answer.
#[tokio::test]
async fn absent_property_mappings_are_their_own_kind_of_missing_resource() {
    let engine = build_engine();
    let router = build_router(&engine);

    // Hypervisors this store holds, differing in how they came to carry no mappings: one
    // freshly imported, one imported and then updated.
    let fresh = import(&router, "hv-no-mappings-fresh", "198.51.100.80").await;
    let updated = import(&router, "hv-no-mappings-updated", "198.51.100.81").await;
    let renamed = call(
        &router,
        "UpdateHypervisor",
        &json!({ "HypervisorArn": updated, "Name": "renamed" }),
    )
    .await;
    assert_eq!(
        renamed.status, 200,
        "UpdateHypervisor must answer 200 on a record this store holds, got {} {:?}",
        renamed.status, renamed.body
    );

    let expected = named_kind(MAPPINGS_NOT_FOUND, MAPPINGS_NOT_FOUND_MESSAGE);
    for (case, arn) in [("freshly imported", &fresh), ("updated", &updated)] {
        let refused = call(
            &router,
            "GetHypervisorPropertyMappings",
            &json!({ "HypervisorArn": arn }),
        )
        .await;
        let answer = refusal_of(&refused);
        assert_eq!(
            answer, expected,
            "case {case:?}: a stored hypervisor with no mappings must answer {expected:?}, \
             got {answer:?}"
        );
        // The two conditions this one operation can reach stay two answers.
        assert_ne!(
            answer,
            named_kind(HYPERVISOR_NOT_FOUND, HYPERVISOR_NOT_FOUND_MESSAGE),
            "case {case:?}: a record the store holds must not be refused as a missing \
             hypervisor"
        );
    }

    // And the ARN of a hypervisor the store does NOT hold reaches the other answer from the
    // very same operation.
    let missing = call(
        &router,
        "GetHypervisorPropertyMappings",
        &json!({ "HypervisorArn": arn_of("hypervisor", "hv-5555555555555555") }),
    )
    .await;
    assert_eq!(
        refusal_of(&missing),
        named_kind(HYPERVISOR_NOT_FOUND, HYPERVISOR_NOT_FOUND_MESSAGE),
        "an ARN this store holds no hypervisor under must answer the missing-hypervisor \
         refusal, got {} {:?}",
        missing.status,
        missing.body
    );
}
