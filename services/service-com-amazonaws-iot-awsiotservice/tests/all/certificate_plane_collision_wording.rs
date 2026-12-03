// SPDX-License-Identifier: CC0-1.0

//! How the two CERTIFICATE planes refuse a registration of material they already hold, end
//! to end over HTTP.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! request signed for the `iot` signing name — through the registration harness the device
//! certificate suite owns (`crate::device_certificate_registration`), so what is asserted
//! is what an AWS SDK client reads off the answer.
//!
//! The rule under test: each certificate plane states a collision in that plane's OWN fixed
//! sentence, and a sentence with no variable part has none interpolated — the record that
//! already exists is reported through `ResourceAlreadyExistsException`'s `resourceId` and
//! `resourceArn` members, which the shape carries for exactly that
//! (`smithy_query(query="shape",shape="ResourceAlreadyExistsException")`). For the DEVICE
//! certificate plane (`RegisterCertificate`, `POST /certificate/register`) that sentence is
//! "The certificate is already provisioned or registered", whole and fixed; for the CA
//! plane (`RegisterCACertificate`, `POST /cacertificate`) it names the member that
//! identifies the existing record, `certificateId`. The two planes are reached through
//! different URIs and remediated by different operations, so neither may be refused in the
//! other's words.
//!
//! The table spans what the rule generalises over rather than one request: both
//! `CertificateMode`s the signing CA is registered in, the repeat naming the signing CA and
//! leaving it to be resolved by the certificate's own issuer, the status the repeat asks
//! for (none, `INACTIVE`, `ACTIVE`), how many times the registration is repeated, several
//! subjects and validity periods, and a region other than the harness default.

use service_com_amazonaws_iot_awsiotservice::state::{
    CERTIFICATE_MODE_DEFAULT, CERTIFICATE_MODE_SNI_ONLY, CERTIFICATE_STATUS_ACTIVE,
    CERTIFICATE_STATUS_INACTIVE,
};

use crate::device_certificate_registration::{
    expected_certificate_arn, expected_certificate_id, Authority, Emulator, Registration, REGION,
};

/// The error shape both planes refuse already-held material with (HTTP 409).
const ALREADY_EXISTS: &str = "ResourceAlreadyExistsException";

/// The whole sentence the DEVICE certificate plane states a repeat registration with: FIXED
/// text, with no variable part at all.
const REGISTERED_CERTIFICATE_SENTENCE: &str = "The certificate is already provisioned or registered";

/// The sentence the CA plane states a repeat registration with, whose one variable part is
/// the `certificateId` of the record the registry already holds.
fn registered_ca_certificate_sentence(certificate_id: &str) -> String {
    format!("Certificate already exists (certificateId: {certificate_id})")
}

/// One row of the device-plane table: how the signer is registered and how the repeat is
/// phrased.
struct Case {
    label: &'static str,
    /// The `certificateMode` the signing CA is registered in.
    ca_mode: &'static str,
    ca_subject: &'static str,
    device_subject: &'static str,
    not_before_year: i32,
    not_after_year: i32,
    /// Whether the repeat names the signing CA, or leaves it to the certificate's issuer.
    names_the_ca: bool,
    /// The `status` the repeat asks for, absent when it names none.
    status: Option<&'static str>,
    /// How many times the registration is repeated after the first one.
    repeats: usize,
    region: &'static str,
}

/// The table: both CA modes, the signer named and resolved by issuer, every form the status
/// member takes, one and several repeats, and a region other than the default.
fn cases() -> Vec<Case> {
    vec![
        Case {
            label: "SNI_ONLY signer, CA named, no status, one repeat",
            ca_mode: CERTIFICATE_MODE_SNI_ONLY,
            ca_subject: "collision-sni-ca.example.com",
            device_subject: "collision-sni-device.example.com",
            not_before_year: 2020,
            not_after_year: 2040,
            names_the_ca: true,
            status: None,
            repeats: 1,
            region: REGION,
        },
        Case {
            label: "SNI_ONLY signer, signer resolved by issuer, status=ACTIVE, three repeats",
            ca_mode: CERTIFICATE_MODE_SNI_ONLY,
            ca_subject: "collision-issuer-ca.example.com",
            device_subject: "collision-issuer-device.example.com",
            not_before_year: 2021,
            not_after_year: 2031,
            names_the_ca: false,
            status: Some(CERTIFICATE_STATUS_ACTIVE),
            repeats: 3,
            region: REGION,
        },
        Case {
            label: "DEFAULT signer, CA named, status=INACTIVE, one repeat",
            ca_mode: CERTIFICATE_MODE_DEFAULT,
            ca_subject: "collision-default-ca.example.com",
            device_subject: "collision-default-device.example.com",
            not_before_year: 2022,
            not_after_year: 2042,
            names_the_ca: true,
            status: Some(CERTIFICATE_STATUS_INACTIVE),
            repeats: 1,
            region: REGION,
        },
        Case {
            label: "DEFAULT signer, signer resolved by issuer, no status, two repeats, eu-west-2",
            ca_mode: CERTIFICATE_MODE_DEFAULT,
            ca_subject: "collision-region-ca.example.com",
            device_subject: "collision-region-device.example.com",
            not_before_year: 2019,
            not_after_year: 2039,
            names_the_ca: false,
            status: None,
            repeats: 2,
            region: "eu-west-2",
        },
    ]
}

/// RULE: a repeat registration of device certificate material is refused in the DEVICE
/// plane's own fixed sentence, which carries no variable part, and reports the record that
/// exists through `resourceId`/`resourceArn`.
#[tokio::test]
async fn a_repeat_device_registration_states_the_device_plane_sentence() {
    for case in cases() {
        let Case {
            label,
            ca_mode,
            ca_subject,
            device_subject,
            not_before_year,
            not_after_year,
            names_the_ca,
            status,
            repeats,
            region,
        } = case;

        let emulator = Emulator::new();
        let authority = Authority::new(ca_subject);
        let ca_pem = authority.pem();
        let registered_ca = emulator.register_ca(region, &ca_pem, ca_mode).await;
        assert_eq!(
            registered_ca.status, 200,
            "case {label:?}: the CA registration must be served, got {registered_ca:?}"
        );

        let device_pem =
            authority.signed_device_certificate(device_subject, not_before_year, not_after_year);
        let certificate_id = expected_certificate_id(&device_pem);

        let request = |status: Option<&'static str>| {
            let mut request = Registration::of(&device_pem).in_region(region);
            if names_the_ca {
                request = request.signed_by(&ca_pem);
            }
            if let Some(status) = status {
                request = request.with_status(status);
            }
            request
        };

        let first = emulator.register(&request(None)).await;
        assert_eq!(
            first.status, 200,
            "case {label:?}: the first registration must be served, got {first:?}"
        );

        for repeat in 1..=repeats {
            let repeated = emulator.register(&request(status)).await;
            assert_eq!(
                repeated.status, 409,
                "case {label:?}: repeat {repeat} expected HTTP 409, got {repeated:?}"
            );
            assert_eq!(
                repeated.code(),
                Some(ALREADY_EXISTS),
                "case {label:?}: repeat {repeat} expected {ALREADY_EXISTS}, got {repeated:?}"
            );
            let message = repeated.message();
            assert_eq!(
                message, REGISTERED_CERTIFICATE_SENTENCE,
                "case {label:?}: repeat {repeat} expected the device plane's sentence \
                 {REGISTERED_CERTIFICATE_SENTENCE:?}, got {message:?}"
            );
            // The sentence has no variable part, so nothing of this one call is in it: not
            // the id of the record that exists, not its ARN, and not the CA plane's wording.
            assert!(
                !message.contains(&certificate_id),
                "case {label:?}: repeat {repeat} expected no certificateId in the sentence, got \
                 {message:?}"
            );
            assert!(
                !message.contains(&expected_certificate_arn(region, &certificate_id)),
                "case {label:?}: repeat {repeat} expected no ARN in the sentence, got {message:?}"
            );
            // The record that exists is reported by the members the shape carries for it.
            assert_eq!(
                repeated.text("resourceId"),
                Some(certificate_id.clone()),
                "case {label:?}: repeat {repeat} expected the existing record's id, got \
                 {repeated:?}"
            );
            assert_eq!(
                repeated.text("resourceArn"),
                Some(expected_certificate_arn(region, &certificate_id)),
                "case {label:?}: repeat {repeat} expected the existing record's ARN, got \
                 {repeated:?}"
            );
        }

        // A refused repeat writes nothing: the record the first registration wrote is the
        // one a reader still reports.
        let described = emulator.describe(region, &certificate_id).await;
        assert_eq!(
            described.status, 200,
            "case {label:?}: the first registration's record must still be readable, got \
             {described:?}"
        );
    }
}

/// RULE: the CA plane states its own collision in its own words, so the two planes never
/// borrow each other's sentence. The rows differ in the CA's `certificateMode` and in how
/// many times the registration is repeated.
#[tokio::test]
async fn a_repeat_ca_registration_states_the_ca_plane_sentence() {
    for (label, mode, subject, repeats) in [
        ("SNI_ONLY CA, one repeat", CERTIFICATE_MODE_SNI_ONLY, "ca-plane-sni.example.com", 1_usize),
        ("DEFAULT CA, two repeats", CERTIFICATE_MODE_DEFAULT, "ca-plane-default.example.com", 2),
    ] {
        let emulator = Emulator::new();
        let authority = Authority::new(subject);
        let ca_pem = authority.pem();
        let first = emulator.register_ca(REGION, &ca_pem, mode).await;
        assert_eq!(
            first.status, 200,
            "case {label:?}: the first CA registration must be served, got {first:?}"
        );
        let ca_certificate_id = first
            .text("certificateId")
            .unwrap_or_else(|| panic!("case {label:?}: no certificateId in {first:?}"));

        for repeat in 1..=repeats {
            let repeated = emulator.register_ca(REGION, &ca_pem, mode).await;
            assert_eq!(
                repeated.status, 409,
                "case {label:?}: repeat {repeat} expected HTTP 409, got {repeated:?}"
            );
            assert_eq!(
                repeated.code(),
                Some(ALREADY_EXISTS),
                "case {label:?}: repeat {repeat} expected {ALREADY_EXISTS}, got {repeated:?}"
            );
            let message = repeated.message();
            let expected = registered_ca_certificate_sentence(&ca_certificate_id);
            assert_eq!(
                message, expected,
                "case {label:?}: repeat {repeat} expected the CA plane's sentence {expected:?}, \
                 got {message:?}"
            );
            assert_ne!(
                message, REGISTERED_CERTIFICATE_SENTENCE,
                "case {label:?}: repeat {repeat} expected the CA plane not to borrow the device \
                 plane's sentence, got {message:?}"
            );
        }
    }
}
