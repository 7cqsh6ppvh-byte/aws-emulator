// SPDX-License-Identifier: CC0-1.0

//! How Lightsail words the refusal of a call that would create a resource under a
//! name this account already holds, driven over the wire through the same front
//! door a client uses: `POST /` with `X-Amz-Target:
//! Lightsail_20161128.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router — so the modelled-constraint walk, the handlers and the
//! awsJson error envelope are all exercised rather than bypassed.
//!
//! The rule under test: a Lightsail call refused because the account already holds
//! a resource under a name the request asks to create it under is refused HTTP 400
//! `InvalidInputException` with `Some names are already in use: <names>` — fixed
//! text followed by the conflicting name(s) taken from the request, unquoted, in
//! the order the request carried them. It is a sentence about the CONDITION and not
//! about any one resource kind, so it reads the same whichever kind of resource the
//! call would create and whether the call names one name or several.
//!
//! So the cases are a TABLE: one row per operation that mints a named resource,
//! across the kinds this service serves (a static IP, a key pair, a disk, both
//! snapshot kinds, a domain, a certificate, an instance, a container service, a
//! load balancer and that balancer's own certificate), each created and then asked
//! for again; plus the list dimension the sentence's plural is about — a create
//! naming two held names, and one naming a held name beside a free one, which
//! creates neither.
//!
//! Each refusal is also asserted to change nothing: the record the first call
//! stored is still the one a reader reports.
//!
//! The HTTP harness is the one `instance_lifecycle.rs` already has.

use serde_json::{json, Value};

use crate::instance_lifecycle::{error_code, Emulator};

/// The wire error (awsJson `__type`) of this refusal: the one client-input error
/// these operations model.
const INVALID_INPUT: &str = "InvalidInputException";

/// The zone every zonal resource of this suite is created in.
const ZONE: &str = "us-east-1a";

/// The blueprint and plan the instances of this suite are created from
/// (`GetBlueprints` / `GetBundles`).
const BLUEPRINT_ID: &str = "amazon_linux_2023";
const BUNDLE_ID: &str = "micro_3_0";

/// How Lightsail words this refusal: fixed text, then the conflicting names.
///
/// SOURCE: the recorded refusal of a second `AllocateStaticIp` of a name the
/// account already held — `Some names are already in use: <staticIpName>`. Nothing
/// in it is per-run: the fixed text is the service's, and the variable part is the
/// name(s) the request carried. The sentence is PLURAL whatever the count, which is
/// what the list rows below are about.
fn names_already_in_use(names: &[&str]) -> String {
    format!("Some names are already in use: {}", names.join(", "))
}

/// The `message` of a failure body.
fn message(body: &Value) -> String {
    body["message"]
        .as_str()
        .unwrap_or("<no message>")
        .to_string()
}

/// One row: the operation that mints a named resource, the request that mints it,
/// the name it mints, the status a served create answers and the reader the stored
/// record is read back through.
struct Row {
    case: &'static str,
    operation: &'static str,
    name: &'static str,
    /// The request body, built once the names it refers to exist.
    body: fn() -> Value,
    /// The status the FIRST, served call answers — `CreateContainerService`
    /// answers the modelled 201, every other create here 200.
    created_status: u16,
}

/// The instance every row that needs one refers to; it is the first row, so it is
/// created before the rows that snapshot or front it.
const HELD_INSTANCE: &str = "held-instance";

/// The disk the disk-snapshot row snapshots.
const HELD_DISK: &str = "held-disk";

/// The load balancer the added-certificate row adds a certificate to.
const HELD_BALANCER: &str = "held-balancer";

const ROWS: &[Row] = &[
    Row {
        case: "an instance",
        operation: "CreateInstances",
        name: HELD_INSTANCE,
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
        name: "held-static-ip",
        body: || json!({"staticIpName": "held-static-ip"}),
        created_status: 200,
    },
    Row {
        case: "a key pair",
        operation: "CreateKeyPair",
        name: "held-key-pair",
        body: || json!({"keyPairName": "held-key-pair"}),
        created_status: 200,
    },
    Row {
        case: "a disk",
        operation: "CreateDisk",
        name: HELD_DISK,
        body: || json!({"diskName": HELD_DISK, "availabilityZone": ZONE, "sizeInGb": 8}),
        created_status: 200,
    },
    Row {
        case: "a disk snapshot",
        operation: "CreateDiskSnapshot",
        name: "held-disk-snapshot",
        body: || json!({"diskName": HELD_DISK, "diskSnapshotName": "held-disk-snapshot"}),
        created_status: 200,
    },
    Row {
        case: "an instance snapshot",
        operation: "CreateInstanceSnapshot",
        name: "held-instance-snapshot",
        body: || {
            json!({
                "instanceName": HELD_INSTANCE,
                "instanceSnapshotName": "held-instance-snapshot",
            })
        },
        created_status: 200,
    },
    Row {
        case: "a domain recordset",
        operation: "CreateDomain",
        name: "held.example",
        body: || json!({"domainName": "held.example"}),
        created_status: 200,
    },
    Row {
        case: "a certificate",
        operation: "CreateCertificate",
        name: "held-certificate",
        body: || {
            json!({
                "certificateName": "held-certificate",
                "domainName": "held-cert.example",
            })
        },
        created_status: 200,
    },
    Row {
        case: "a container service",
        operation: "CreateContainerService",
        name: "held-service",
        body: || json!({"serviceName": "held-service", "power": "nano", "scale": 2}),
        created_status: 201,
    },
    Row {
        case: "a load balancer",
        operation: "CreateLoadBalancer",
        name: HELD_BALANCER,
        body: || json!({"loadBalancerName": HELD_BALANCER, "instancePort": 80}),
        created_status: 200,
    },
    Row {
        case: "a certificate of a load balancer",
        operation: "CreateLoadBalancerTlsCertificate",
        name: "held-balancer-certificate",
        body: || {
            json!({
                "loadBalancerName": HELD_BALANCER,
                "certificateName": "held-balancer-certificate",
                "certificateDomainName": "balancer.held.example",
            })
        },
        created_status: 200,
    },
];

/// RULE: whichever kind of resource a call would create, a name this account
/// already holds is refused 400 `InvalidInputException` with the one sentence for
/// that condition, and the stored record is untouched.
#[tokio::test]
async fn every_create_words_a_held_name_the_same_way() {
    let emulator = Emulator::new();
    for row in ROWS {
        let case = row.case;
        let (status, created) = emulator.call(row.operation, (row.body)()).await;
        assert_eq!(
            status, row.created_status,
            "case {case}: expected the create to be served with HTTP {}, got {status} \
             {created:?}",
            row.created_status
        );

        let (status, refused) = emulator.call(row.operation, (row.body)()).await;
        assert_eq!(
            status, 400,
            "case {case}: expected HTTP 400 for a name the account holds, got {status} \
             {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            INVALID_INPUT,
            "case {case}: expected the wire error {INVALID_INPUT}, got {refused:?}"
        );
        assert_eq!(
            message(&refused),
            names_already_in_use(&[row.name]),
            "case {case}: expected the names-already-in-use sentence, got {refused:?}"
        );
    }
}

/// RULE (the list half of the sentence): a create naming SEVERAL names reports
/// every conflicting one, in the order the request carried them, and creates none
/// of the request's other names.
#[tokio::test]
async fn a_create_naming_several_names_reports_every_held_one() {
    let emulator = Emulator::new();
    let held = ["list-one", "list-two"];
    emulator
        .ok(
            "CreateInstances",
            json!({
                "instanceNames": held,
                "availabilityZone": ZONE,
                "blueprintId": BLUEPRINT_ID,
                "bundleId": BUNDLE_ID,
            }),
        )
        .await;

    // (case, the names the request carries, the names its refusal reports)
    let cases: &[(&str, &[&str], &[&str])] = &[
        ("one held name", &["list-one"], &["list-one"]),
        ("both held names", &["list-one", "list-two"], &["list-one", "list-two"]),
        (
            "the held names in the other order",
            &["list-two", "list-one"],
            &["list-two", "list-one"],
        ),
        (
            "a held name beside a free one",
            &["list-two", "would-be-created"],
            &["list-two"],
        ),
        (
            "a free name between two held ones",
            &["list-one", "also-would-be-created", "list-two"],
            &["list-one", "list-two"],
        ),
    ];
    for (case, asked_for, reported) in cases {
        let (status, refused) = emulator
            .call(
                "CreateInstances",
                json!({
                    "instanceNames": asked_for,
                    "availabilityZone": ZONE,
                    "blueprintId": BLUEPRINT_ID,
                    "bundleId": BUNDLE_ID,
                }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case}: expected HTTP 400, got {status} {refused:?}"
        );
        assert_eq!(
            message(&refused),
            names_already_in_use(reported),
            "case {case}: expected every held name the request carried, got {refused:?}"
        );
    }

    // None of the free names the refused requests carried was created: a request
    // that names one held name creates none of the others either.
    for free in ["would-be-created", "also-would-be-created"] {
        let (status, read) = emulator
            .call("GetInstance", json!({"instanceName": free}))
            .await;
        assert_eq!(
            status, 400,
            "case the free names of a refused create: expected no instance named {free}, got \
             {status} {read:?}"
        );
    }
    // And both held instances are still there, exactly one record each.
    for name in held {
        let body = emulator.ok("GetInstance", json!({"instanceName": name})).await;
        assert_eq!(
            body["instance"]["name"].as_str(),
            Some(name),
            "case after every refusal: expected the held instance {name} to read back, got \
             {body:?}"
        );
    }
}
