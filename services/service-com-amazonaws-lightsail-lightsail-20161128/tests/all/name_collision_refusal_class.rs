// SPDX-License-Identifier: CC0-1.0

//! The CLASS a Lightsail refusal reports when the account already holds a
//! resource under a name the call asks to create it under — driven over the
//! wire.
//!
//! Every case here goes through the same front door a client uses: `POST /` with
//! `X-Amz-Target: Lightsail_20161128.<Operation>` and an `awsJson1_1` body,
//! dispatched by the multi-service router, so the modelled-constraint walk, the
//! handlers and the awsJson error envelope are all exercised rather than
//! bypassed.
//!
//! The rule under test: a call refused because this account already holds a
//! resource under a name the request would create is answered HTTP 400
//! `InvalidInputException` whose body `code` is `NameExists` — the class a client
//! branches on to retry under another name — beside the sentence for that
//! condition, `Some names are already in use: <names>`. The class belongs to the
//! CONDITION and not to the operation: every call that mints a named resource
//! reports it, whichever kind of resource that is and however many names the
//! request carried, while a refusal of another class answered by the very same
//! operation keeps its own class.
//!
//! The sibling `name_already_in_use_wording.rs` pins the sentence and
//! `client_error_body_code.rs` the class of a plain input-validation refusal;
//! this suite pins the pair for the collision.

use serde_json::{json, Value};

use crate::instance_lifecycle::{error_code, Emulator};

/// The wire error (awsJson `__type`) every refusal in this suite is answered in.
const INVALID_INPUT: &str = "InvalidInputException";

/// The body `code` Lightsail reports for a name this account already holds.
///
/// SOURCE: the recorded refusal of a second `CreateInstanceSnapshot` onto a
/// snapshot name the account already held.
const NAME_EXISTS: &str = "NameExists";

/// The body `code` Lightsail reports for a value that breaks a validation rule —
/// here only to show the class follows the refusal and not the operation.
const INVALID_PARAMS: &str = "InvalidParams";

/// The zone every zonal resource of this suite is created in.
const ZONE: &str = "us-east-1a";

/// The blueprint and plan the instances of this suite are created from
/// (`GetBlueprints` / `GetBundles`).
const BLUEPRINT_ID: &str = "amazon_linux_2023";
/// See [`BLUEPRINT_ID`].
const BUNDLE_ID: &str = "micro_3_0";

/// The instance every row that snapshots or fronts one refers to.
const HELD_INSTANCE: &str = "class-held-instance";
/// The disk the disk-snapshot row snapshots.
const HELD_DISK: &str = "class-held-disk";
/// The load balancer the added-certificate row adds a certificate to.
const HELD_BALANCER: &str = "class-held-balancer";

/// How Lightsail words this refusal: fixed text, then the conflicting names in
/// the order the request carried them.
fn names_already_in_use(names: &[&str]) -> String {
    format!("Some names are already in use: {}", names.join(", "))
}

/// One row: the call that mints a named resource, the request that mints it, the
/// names its refusal must report, and the status the first, served call answers.
struct Row {
    case: &'static str,
    operation: &'static str,
    /// The names the refusal reports, in request order.
    names: &'static [&'static str],
    body: fn() -> Value,
    created_status: u16,
}

/// The table: one row per kind of named resource this service mints, plus the
/// LIST dimension — a request naming two held names — since the condition is
/// about the names the request carried and not about their count.
const ROWS: &[Row] = &[
    Row {
        case: "an instance",
        operation: "CreateInstances",
        names: &[HELD_INSTANCE],
        body: || {
            json!({
                "instanceNames": [HELD_INSTANCE],
                "availabilityZone": ZONE,
                "blueprintId": BLUEPRINT_ID,
                "bundleId": BUNDLE_ID,
            })
        },
        created_status: 200,
    },
    Row {
        case: "a static IP",
        operation: "AllocateStaticIp",
        names: &["class-held-static-ip"],
        body: || json!({"staticIpName": "class-held-static-ip"}),
        created_status: 200,
    },
    Row {
        case: "a key pair",
        operation: "CreateKeyPair",
        names: &["class-held-key-pair"],
        body: || json!({"keyPairName": "class-held-key-pair"}),
        created_status: 200,
    },
    Row {
        case: "a block storage disk",
        operation: "CreateDisk",
        names: &[HELD_DISK],
        body: || json!({"diskName": HELD_DISK, "availabilityZone": ZONE, "sizeInGb": 8}),
        created_status: 200,
    },
    Row {
        case: "a disk snapshot",
        operation: "CreateDiskSnapshot",
        names: &["class-held-disk-snapshot"],
        body: || json!({"diskName": HELD_DISK, "diskSnapshotName": "class-held-disk-snapshot"}),
        created_status: 200,
    },
    Row {
        case: "an instance snapshot",
        operation: "CreateInstanceSnapshot",
        names: &["class-held-instance-snapshot"],
        body: || {
            json!({
                "instanceName": HELD_INSTANCE,
                "instanceSnapshotName": "class-held-instance-snapshot",
            })
        },
        created_status: 200,
    },
    Row {
        case: "a DNS zone",
        operation: "CreateDomain",
        names: &["class-held.example"],
        body: || json!({"domainName": "class-held.example"}),
        created_status: 200,
    },
    Row {
        case: "a certificate",
        operation: "CreateCertificate",
        names: &["class-held-certificate"],
        body: || {
            json!({
                "certificateName": "class-held-certificate",
                "domainName": "class-held-cert.example",
            })
        },
        created_status: 200,
    },
    Row {
        case: "a container service",
        operation: "CreateContainerService",
        names: &["class-held-service"],
        body: || json!({"serviceName": "class-held-service", "power": "nano", "scale": 2}),
        created_status: 201,
    },
    Row {
        case: "a load balancer",
        operation: "CreateLoadBalancer",
        names: &[HELD_BALANCER],
        body: || json!({"loadBalancerName": HELD_BALANCER, "instancePort": 80}),
        created_status: 200,
    },
    Row {
        case: "a certificate of a load balancer",
        operation: "CreateLoadBalancerTlsCertificate",
        names: &["class-held-balancer-certificate"],
        body: || {
            json!({
                "loadBalancerName": HELD_BALANCER,
                "certificateName": "class-held-balancer-certificate",
                "certificateDomainName": "balancer.class-held.example",
            })
        },
        created_status: 200,
    },
    Row {
        case: "two instances a second create names again",
        operation: "CreateInstances",
        names: &["class-held-pair-one", "class-held-pair-two"],
        body: || {
            json!({
                "instanceNames": ["class-held-pair-one", "class-held-pair-two"],
                "availabilityZone": ZONE,
                "blueprintId": BLUEPRINT_ID,
                "bundleId": BUNDLE_ID,
            })
        },
        created_status: 200,
    },
];

/// Assert `status`/`body` is a 400 `InvalidInputException` whose body `code` is
/// `code`.
fn assert_class(case: &str, status: u16, body: &Value, code: &str) {
    assert_eq!(
        status, 400,
        "case {case}: expected HTTP 400, got {status} {body:?}"
    );
    assert_eq!(
        error_code(body),
        INVALID_INPUT,
        "case {case}: expected the wire error {INVALID_INPUT}, got {body:?}"
    );
    assert_eq!(
        body["code"].as_str(),
        Some(code),
        "case {case}: expected the body code {code}, got {body:?}"
    );
}

/// RULE: whichever kind of resource a call would create, and however many names
/// it carries, a name this account already holds is refused with the
/// `NameExists` class beside the one sentence for that condition.
#[tokio::test]
async fn every_held_name_is_refused_with_the_name_exists_class() {
    let emulator = Emulator::new();
    for row in ROWS {
        let case = row.case;
        let (status, created) = emulator.call(row.operation, (row.body)()).await;
        assert_eq!(
            status, row.created_status,
            "case {case}: expected the create to be served with HTTP {}, got {status} {created:?}",
            row.created_status
        );

        let (status, refused) = emulator.call(row.operation, (row.body)()).await;
        assert_class(case, status, &refused, NAME_EXISTS);
        assert_eq!(
            refused["message"].as_str(),
            Some(names_already_in_use(row.names).as_str()),
            "case {case}: expected the names-already-in-use sentence, got {refused:?}"
        );
        // Not the generic malformed-parameter class: a client that reads `code`
        // must be able to tell "retry under another name" from "fix this value".
        assert_ne!(
            refused["code"].as_str(),
            Some(INVALID_PARAMS),
            "case {case}: a held name is no malformed parameter, got {refused:?}"
        );
    }
}

/// RULE (the other half): the class follows the REFUSAL, so the same operations
/// report their own class for a refusal that is not a name collision — and a
/// request whose name is free is served rather than refused at all.
#[tokio::test]
async fn a_refusal_that_is_not_a_collision_keeps_its_own_class() {
    let emulator = Emulator::new();

    // (case, operation, body) — one row per operation above that also refuses
    // something else: a size outside the published range, a plan the catalog
    // does not publish, and a port outside the modelled range.
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a disk below the smallest size this service accepts",
            "CreateDisk",
            json!({"diskName": "class-small-disk", "availabilityZone": ZONE, "sizeInGb": 1}),
        ),
        (
            "an instance on a plan the catalog does not publish",
            "CreateInstances",
            json!({
                "instanceNames": ["class-unknown-plan"],
                "availabilityZone": ZONE,
                "blueprintId": BLUEPRINT_ID,
                "bundleId": "not_a_published_bundle",
            }),
        ),
        (
            "a container service on a power the catalog does not publish",
            "CreateContainerService",
            json!({"serviceName": "class-unknown-power", "power": "enormous", "scale": 2}),
        ),
    ];
    for (case, operation, body) in rows {
        let (status, refused) = emulator.call(operation, body).await;
        assert_eq!(
            status, 400,
            "case {case}: expected HTTP 400, got {status} {refused:?}"
        );
        assert_ne!(
            refused["code"].as_str(),
            Some(NAME_EXISTS),
            "case {case}: nothing about this request is a held name, got {refused:?}"
        );
    }

    // A free name is served: the refusals above are about the name the request
    // carried and not about the operation.
    for name in ["class-free-static-ip", "class_free_static_ip_2"] {
        let (status, body) = emulator
            .call("AllocateStaticIp", json!({"staticIpName": name}))
            .await;
        assert_eq!(
            status, 200,
            "case allocating the free name {name}: expected it served, got {status} {body:?}"
        );
    }
}

/// RULE: a refused create writes nothing, so the record the first call stored is
/// still the one a reader reports and the refusal can be retried under another
/// name.
#[tokio::test]
async fn a_collision_leaves_the_held_record_and_frees_nothing() {
    let emulator = Emulator::new();
    emulator
        .ok("AllocateStaticIp", json!({"staticIpName": "class-kept-ip"}))
        .await;
    let first = emulator
        .ok("GetStaticIp", json!({"staticIpName": "class-kept-ip"}))
        .await["staticIp"]
        .clone();

    let (status, refused) = emulator
        .call("AllocateStaticIp", json!({"staticIpName": "class-kept-ip"}))
        .await;
    assert_class("a second allocation of a held name", status, &refused, NAME_EXISTS);

    let after = emulator
        .ok("GetStaticIp", json!({"staticIpName": "class-kept-ip"}))
        .await["staticIp"]
        .clone();
    assert_eq!(
        after, first,
        "case after the refusal: expected the held record untouched, got {after:?}"
    );

    // The repair the class names works: the same call under another name is
    // served.
    emulator
        .ok(
            "AllocateStaticIp",
            json!({"staticIpName": "class-kept-ip-retry"}),
        )
        .await;
}
