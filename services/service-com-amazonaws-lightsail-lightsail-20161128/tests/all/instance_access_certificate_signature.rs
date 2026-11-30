// SPDX-License-Identifier: CC0-1.0

//! The SIGNATURE on the temporary access certificate `GetInstanceAccessDetails` reports,
//! driven over the same front door a client uses.
//!
//! RULE: an OpenSSH certificate carries the public key of the authority that issued it and
//! a signature by that authority over everything else in it, so a verifier that resolves
//! the authority from the certificate accepts the certificate inside its validity window —
//! and rejects it under any other authority, or at an instant outside that window. That is
//! the whole value of a certificate: a client presented with one checks it against the
//! authority it trusts, so a certificate whose signature does not verify is not a
//! certificate.
//!
//! [`super::instance_access_details`] already asserts WHAT the certificate states — the key
//! it is issued over, the user it names, the instant it expires. This suite asserts that
//! the certificate is SIGNED, which no member of the response states.
//!
//! The rows differ along what the rule generalises over: the blueprint platform and the
//! Region, which is what decides the login user a certificate is issued for and therefore
//! which accesses get a certificate at all. The instant each check runs at is read off the
//! certificate itself, so nothing here depends on how fast the host runs.

use serde_json::{json, Value};

use crate::instance_lifecycle::{wait_for_state, Emulator};

/// The algorithm the key material this emulator issues is of, OpenSSH's own default.
const SSH_ED25519: &str = "ssh-ed25519";

/// How many bytes an Ed25519 signature is: the `R` and `S` encoding of RFC 8032 §5.1.6,
/// 32 bytes each.
const SIGNATURE_BYTES: usize = 64;

/// One instance to grant access to. Every row's blueprint publishes a login user, which
/// is what an access to it is issued a certificate for.
#[derive(Debug)]
struct Row {
    /// What this row is, named in every assertion.
    case: &'static str,
    /// The availability zone the instance is created in
    /// (`crate::state::REGION_SPECS`).
    availability_zone: &'static str,
    /// The Region the calls are signed for.
    region: &'static str,
    /// The blueprint the instance runs (`crate::state::BLUEPRINTS`).
    blueprint_id: &'static str,
    /// The bundle it runs on (`crate::state::BUNDLE_SPECS`).
    bundle_id: &'static str,
}

/// The table every case here runs: three platforms in three Regions.
const ROWS: &[Row] = &[
    Row {
        case: "amazon linux in us-east-1",
        availability_zone: "us-east-1a",
        region: "us-east-1",
        blueprint_id: "amazon_linux_2023",
        bundle_id: "micro_3_0",
    },
    Row {
        case: "ubuntu in us-west-2",
        availability_zone: "us-west-2b",
        region: "us-west-2",
        blueprint_id: "ubuntu_22_04",
        bundle_id: "nano_3_0",
    },
    Row {
        case: "windows in ap-northeast-1",
        availability_zone: "ap-northeast-1c",
        region: "ap-northeast-1",
        blueprint_id: "windows_server_2022",
        bundle_id: "large_3_0",
    },
];

/// The access details of a running instance created for `row` under `name`.
async fn granted_access(emulator: &Emulator, row: &Row, name: &str) -> Value {
    emulator
        .ok_at(
            None,
            Some(row.region),
            "CreateInstances",
            json!({
                "instanceNames": [name],
                "availabilityZone": row.availability_zone,
                "blueprintId": row.blueprint_id,
                "bundleId": row.bundle_id,
            }),
        )
        .await;
    wait_for_state(emulator, name, "running").await;
    emulator
        .ok_at(
            None,
            Some(row.region),
            "GetInstanceAccessDetails",
            json!({"instanceName": name}),
        )
        .await["accessDetails"]
        .clone()
}

/// The `certKey` of `details` as an OpenSSH certificate, or a panic naming the case.
fn certificate(case: &str, details: &Value) -> ssh_key::Certificate {
    let cert_key = details["certKey"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: expected a certKey, got {details:?}"));
    ssh_key::Certificate::from_openssh(cert_key).unwrap_or_else(|error| {
        panic!("case {case}: certKey must be an OpenSSH certificate, got {error}: {cert_key}")
    })
}

/// The fingerprint of a key NO authority of this emulator holds: a key generated here, so
/// the rejection below is about the authority rather than about a malformed value.
fn other_authority_fingerprint() -> ssh_key::Fingerprint {
    let mut seed = [0u8; ssh_key::private::Ed25519PrivateKey::BYTE_SIZE];
    getrandom::fill(&mut seed).expect("the operating system's entropy");
    let keypair = ssh_key::private::Ed25519Keypair::from(
        ssh_key::private::Ed25519PrivateKey::from_bytes(&seed),
    );
    ssh_key::PrivateKey::from(keypair)
        .public_key()
        .key_data()
        .fingerprint(ssh_key::HashAlg::Sha256)
}

/// RULE: the certificate verifies under the authority it names, inside its own validity
/// window.
#[tokio::test]
async fn the_access_certificate_verifies_under_the_authority_it_names() {
    for row in ROWS {
        let emulator = Emulator::new();
        let details = granted_access(&emulator, row, "cert-signature").await;
        let certificate = certificate(row.case, &details);

        assert_eq!(
            certificate.signature_key().algorithm().as_str(),
            SSH_ED25519,
            "case {}: expected an {SSH_ED25519} authority, got {:?}",
            row.case,
            certificate.signature_key().algorithm()
        );
        assert_eq!(
            certificate.signature().as_bytes().len(),
            SIGNATURE_BYTES,
            "case {}: expected a {SIGNATURE_BYTES}-byte Ed25519 signature, got {}",
            row.case,
            certificate.signature().as_bytes().len()
        );

        // The instant is the certificate's own first valid second, so the check runs
        // inside the window whatever the clock says afterwards.
        let authority = certificate
            .signature_key()
            .fingerprint(ssh_key::HashAlg::Sha256);
        let validated = certificate.validate_at(certificate.valid_after(), &[authority]);
        assert!(
            validated.is_ok(),
            "case {}: the certificate must verify under the key it names, got {validated:?}",
            row.case
        );
    }
}

/// RULE, the other side: a verifier that trusts another authority, or that checks the
/// certificate outside its window, rejects it.
#[tokio::test]
async fn the_access_certificate_is_rejected_under_another_authority_or_outside_its_window() {
    for row in ROWS {
        let emulator = Emulator::new();
        let details = granted_access(&emulator, row, "cert-rejection").await;
        let certificate = certificate(row.case, &details);
        let authority = certificate
            .signature_key()
            .fingerprint(ssh_key::HashAlg::Sha256);

        let other = other_authority_fingerprint();
        let under_other = certificate.validate_at(certificate.valid_after(), &[other]);
        assert!(
            under_other.is_err(),
            "case {}: a certificate of another authority must not validate, got \
             {under_other:?}",
            row.case
        );

        for (what, instant) in [
            ("one second before it is valid", certificate.valid_after() - 1),
            ("the second it expires", certificate.valid_before()),
            ("long after it expires", certificate.valid_before() + 86_400),
        ] {
            let outside = certificate.validate_at(instant, &[authority]);
            assert!(
                outside.is_err(),
                "case {}: {what} is outside the certificate's window, got {outside:?}",
                row.case
            );
        }
    }
}
