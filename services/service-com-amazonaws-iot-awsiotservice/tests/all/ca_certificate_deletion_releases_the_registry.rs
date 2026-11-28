// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of what a successful `DeleteCACertificate` RELEASES in the
//! account's CA registry.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! request signed for the `iot` signing name — so what is asserted is what an AWS SDK
//! client would see, not an internal function's return value.
//!
//! The rule under test: a delete of a registered resource removes exactly the one record
//! the request's identity names, so every claim the registry made ON BEHALF of that record
//! stops holding. For a CA certificate ("Deletes a registered CA certificate",
//! `DELETE /cacertificate/{certificateId}`) the record's identity is the certificate's own
//! fingerprint — the modelled `CertificateId`, `length 64..64, pattern ^(0x)?[a-fA-F0-9]+$`,
//! which `RegisterCACertificate` mints as the SHA-256 digest of the certificate's DER — so
//! once the delete has taken the record:
//!
//! * the registry holds nothing under that id: the reader answers `ResourceNotFoundException`
//!   (404), and so does a second delete, which is a miss rather than a second success;
//! * the same material registers AGAIN, under that same id, as a FRESH record whose members
//!   come from the SECOND request (its status, its auto-registration status and its
//!   registration configuration) and whose `customerVersion` is back to the first version
//!   with a new `generationId` — where the repeat registration of material the registry
//!   still holds is the documented collision, `ResourceAlreadyExistsException` (409);
//! * the slot the record occupied under the documented per-subject limit ("You can register
//!   up to 10 CA certificates with the same CA subject field per Amazon Web Services
//!   account") is free again, so a registration the limit had refused with
//!   `LimitExceededException` (410) succeeds;
//! * and nothing else moves: the account's other CA records — those under the SAME CA
//!   subject included — and the device certificates in the separate device plane stay
//!   exactly as they were.
//!
//! The tables span what that rule generalises over rather than one request: the forms a
//! registration takes on the wire (both `CertificateMode` values plus the mode left out
//! altogether, `setAsActive` and `allowAutoRegistration` absent, `false` and `true`, a
//! `registrationConfig` and `tags` present and absent) and the state the record is deleted
//! from (registered `INACTIVE`, or registered `ACTIVE` and deactivated through
//! `UpdateCACertificate` after the delete it refuses). Every id, status and version is read
//! out of the operations themselves, never from a literal in this file.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::state::{
    AUTO_REGISTRATION_DISABLE, AUTO_REGISTRATION_ENABLE, CA_CERTIFICATE_STATUS_ACTIVE,
    CA_CERTIFICATE_STATUS_INACTIVE, CERTIFICATE_MODE_DEFAULT, CERTIFICATE_MODE_SNI_ONLY,
    FIRST_CERTIFICATE_CUSTOMER_VERSION, MAX_CA_CERTIFICATES_PER_SUBJECT,
};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use sha2::{Digest, Sha256};
use smithy_server_runtime::MultiServiceRouter;
use x509_cert::der::{DecodePem, Encode};
use x509_cert::Certificate;

/// The region this suite signs for.
const REGION: &str = "ap-south-1";

/// The sentence every operation addressing ONE registered CA certificate refuses an id the
/// account's CA registry holds none under with.
const MISSING_CA_CERTIFICATE: &str = "Requested CA Certificate does not exist.";

/// The sentence a delete refuses a CA certificate that is still `ACTIVE` with, up to the id
/// the request carried.
fn active_deletion_refusal(certificate_id: &str) -> String {
    format!("CA Certificate must be deactivated (not ACTIVE) before deletion. Id: {certificate_id}")
}

/// The sentence a registration of material the registry ALREADY holds is refused with,
/// naming the member that identifies the existing record.
fn already_registered(certificate_id: &str) -> String {
    format!("Certificate already exists (certificateId: {certificate_id})")
}

/// The sentence a registration past the documented per-subject limit is refused with, with
/// the figure taken from the constant that enforces it — the limit
/// `RegisterCACertificate` documents.
fn subject_limit_refusal() -> String {
    format!(
        "You can register up to {MAX_CA_CERTIFICATES_PER_SUBJECT} CA certificates with the same \
         CA subject field per Amazon Web Services account"
    )
}

/// A SigV4 `Authorization` header whose credential scope names the `iot` signing name and
/// region: the scope is how the router picks the claiming service. The signature itself is
/// never checked here — the harness turns request authentication off, exactly as an
/// unauthenticated emulator runs.
fn signed_for_iot() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTIOT/20260101/{REGION}/iot/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=0000"
    )
}

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_code: Option<String>,
    body: Value,
}

impl Reply {
    /// The error shape the answer names, as a client reads it: the `x-amzn-errortype`
    /// header up to the `:` that introduces the shape's documentation URI.
    fn code(&self) -> String {
        self.error_code
            .as_deref()
            .map(|value| value.split(':').next().unwrap_or(value).to_string())
            .unwrap_or_default()
    }

    /// The `message` of an error body.
    fn message(&self) -> String {
        self.string("message").unwrap_or_default()
    }

    /// A string member of the body.
    fn string(&self, name: &str) -> Option<String> {
        self.body
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// A member of the reported `CACertificateDescription` (and of the
    /// `CertificateDescription` the device plane reports, which nests the same way).
    fn described(&self, name: &str) -> Option<&Value> {
        self.body
            .get("certificateDescription")
            .and_then(|description| description.get(name))
    }

    /// A string member of the reported description.
    fn described_text(&self, name: &str) -> Option<String> {
        self.described(name)
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// The whole body, for an assertion's failure text.
    fn text(&self) -> String {
        self.body.to_string()
    }
}

/// The emulator under test: ONE shared engine with the IoT service mounted on it, reached
/// the way the production router reaches it.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://iot.{REGION}.amazonaws.com{path}"))
            .header("authorization", signed_for_iot())
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_code,
            body,
        }
    }

    /// `RegisterCACertificate`: `POST /cacertificate`, with `setAsActive` and
    /// `allowAutoRegistration` bound as `@httpQuery` parameters — absent from the query when
    /// the case names none — and everything else in the body.
    async fn register_ca(&self, request: &Registration) -> Reply {
        let mut query: Vec<String> = Vec::new();
        if let Some(set_as_active) = request.set_as_active {
            query.push(format!("setAsActive={set_as_active}"));
        }
        if let Some(allow_auto_registration) = request.allow_auto_registration {
            query.push(format!("allowAutoRegistration={allow_auto_registration}"));
        }
        let path = if query.is_empty() {
            "/cacertificate".to_string()
        } else {
            format!("/cacertificate?{}", query.join("&"))
        };

        let mut body = json!({ "caCertificate": request.ca_certificate });
        if let Some(mode) = request.certificate_mode {
            body["certificateMode"] = json!(mode);
        }
        if let Some(verification) = &request.verification_certificate {
            body["verificationCertificate"] = json!(verification);
        }
        if let Some(configuration) = &request.registration_config {
            body["registrationConfig"] = configuration.clone();
        }
        if let Some(tags) = &request.tags {
            body["tags"] = tags.clone();
        }
        self.call("POST", &path, Some(&body)).await
    }

    /// `DescribeCACertificate`: `GET /cacertificate/{certificateId}`.
    async fn describe_ca(&self, certificate_id: &str) -> Reply {
        self.call("GET", &format!("/cacertificate/{certificate_id}"), None)
            .await
    }

    /// `DeleteCACertificate`: `DELETE /cacertificate/{certificateId}`.
    async fn delete_ca(&self, certificate_id: &str) -> Reply {
        self.call("DELETE", &format!("/cacertificate/{certificate_id}"), None)
            .await
    }

    /// `UpdateCACertificate`: `PUT /cacertificate/{certificateId}?newStatus=…`, the
    /// remediation the delete's refusal points a caller at.
    async fn update_ca_status(&self, certificate_id: &str, new_status: &str) -> Reply {
        self.call(
            "PUT",
            &format!("/cacertificate/{certificate_id}?newStatus={new_status}"),
            Some(&json!({})),
        )
        .await
    }

    /// `CreateKeysAndCertificate`: `POST /keys-and-certificate`, which issues a DEVICE
    /// certificate — a record of the separate device plane, which a CA delete must leave
    /// alone.
    async fn create_device_certificate(&self) -> Reply {
        self.call("POST", "/keys-and-certificate?setAsActive=false", None)
            .await
    }

    /// `DescribeCertificate`: `GET /certificates/{certificateId}` — the DEVICE plane's
    /// reader.
    async fn describe_device_certificate(&self, certificate_id: &str) -> Reply {
        self.call("GET", &format!("/certificates/{certificate_id}"), None)
            .await
    }
}

/// One `RegisterCACertificate` request, as a case names it.
#[derive(Clone)]
struct Registration {
    ca_certificate: String,
    verification_certificate: Option<String>,
    certificate_mode: Option<&'static str>,
    set_as_active: Option<bool>,
    allow_auto_registration: Option<bool>,
    registration_config: Option<Value>,
    tags: Option<Value>,
}

impl Registration {
    /// A registration of `ca_certificate` in `SNI_ONLY` mode, which is the mode that carries
    /// no verification certificate: the shortest legal request.
    fn sni_only(ca_certificate: &str) -> Self {
        Self {
            ca_certificate: ca_certificate.to_string(),
            verification_certificate: None,
            certificate_mode: Some(CERTIFICATE_MODE_SNI_ONLY),
            set_as_active: None,
            allow_auto_registration: None,
            registration_config: None,
            tags: None,
        }
    }
}

/// A self-signed certificate AUTHORITY under `common_name`, as the PEM a caller registers.
///
/// Every call generates a fresh key pair, so two certificates under one common name are
/// different material with the same SUBJECT — which is what the documented per-subject limit
/// counts.
fn ca_certificate(common_name: &str) -> String {
    certificate(
        common_name,
        ::rcgen::IsCa::Ca(::rcgen::BasicConstraints::Unconstrained),
    )
}

/// The private key verification certificate a `DEFAULT`-mode registration must carry:
/// readable certificate material, which is what that member is read as.
fn verification_certificate(common_name: &str) -> String {
    certificate(common_name, ::rcgen::IsCa::ExplicitNoCa)
}

/// The certificate the two helpers above differ only in the `basicConstraints` of.
fn certificate(common_name: &str, is_ca: ::rcgen::IsCa) -> String {
    let key = ::rcgen::KeyPair::generate().expect("a key pair is generated");
    let mut params =
        ::rcgen::CertificateParams::new(Vec::<String>::new()).expect("certificate parameters");
    let mut subject = ::rcgen::DistinguishedName::new();
    subject.push(::rcgen::DnType::CommonName, common_name);
    params.distinguished_name = subject;
    params.not_before = ::rcgen::date_time_ymd(2020, 1, 1);
    params.not_after = ::rcgen::date_time_ymd(2040, 1, 1);
    params.is_ca = is_ca;
    params
        .self_signed(&key)
        .expect("a self-signed certificate")
        .pem()
}

/// The `certificateId` a registration of `pem` reports: the SHA-256 digest of the
/// certificate's own DER, hex encoded — computed here from the material the case registered,
/// so an assertion about the id does not read it out of the answer it is checking.
fn fingerprint(pem: &str) -> String {
    let der = Certificate::from_pem(pem.trim().as_bytes())
        .expect("the test material is a certificate")
        .to_der()
        .expect("the certificate re-encodes");
    let mut hasher = Sha256::new();
    hasher.update(&der);
    ::hex::encode(hasher.finalize())
}

/// One form a registration takes on the wire, and the record it therefore writes.
struct Form {
    label: &'static str,
    common_name: &'static str,
    /// `certificateMode`, or `None` for the member left out — which "defaults to DEFAULT"
    /// and therefore still needs a verification certificate.
    certificate_mode: Option<&'static str>,
    set_as_active: Option<bool>,
    allow_auto_registration: Option<bool>,
    registration_config: Option<Value>,
    tags: Option<Value>,
}

impl Form {
    /// The status the registration resolves: `setAsActive` is modelled `default false`, so
    /// anything but an explicit `true` registers the CA `INACTIVE`.
    fn expected_status(&self) -> &'static str {
        if self.set_as_active == Some(true) {
            CA_CERTIFICATE_STATUS_ACTIVE
        } else {
            CA_CERTIFICATE_STATUS_INACTIVE
        }
    }

    /// The auto-registration status it resolves, `allowAutoRegistration` being modelled
    /// `default false` the same way.
    fn expected_auto_registration(&self) -> &'static str {
        if self.allow_auto_registration == Some(true) {
            AUTO_REGISTRATION_ENABLE
        } else {
            AUTO_REGISTRATION_DISABLE
        }
    }

    /// This form as a request over `ca_certificate`, with the verification certificate the
    /// mode requires.
    fn request(&self, ca_certificate: &str, verification: &str) -> Registration {
        let needs_verification = self.certificate_mode != Some(CERTIFICATE_MODE_SNI_ONLY);
        Registration {
            ca_certificate: ca_certificate.to_string(),
            verification_certificate: needs_verification.then(|| verification.to_string()),
            certificate_mode: self.certificate_mode,
            set_as_active: self.set_as_active,
            allow_auto_registration: self.allow_auto_registration,
            registration_config: self.registration_config.clone(),
            tags: self.tags.clone(),
        }
    }
}

/// The forms a registration takes, each the record a delete is then driven over. The
/// `registrationConfig` members are the ones the shape carries
/// (`smithy_query(query="shape",shape="RegistrationConfig")`: `templateBody`, `roleArn`,
/// `templateName`).
fn forms() -> Vec<Form> {
    vec![
        Form {
            label: "SNI_ONLY with nothing else named",
            common_name: "release-sni-plain",
            certificate_mode: Some(CERTIFICATE_MODE_SNI_ONLY),
            set_as_active: None,
            allow_auto_registration: None,
            registration_config: None,
            tags: None,
        },
        Form {
            label: "SNI_ONLY, ACTIVE and auto-registering, with a registration config",
            common_name: "release-sni-active",
            certificate_mode: Some(CERTIFICATE_MODE_SNI_ONLY),
            set_as_active: Some(true),
            allow_auto_registration: Some(true),
            registration_config: Some(json!({
                "templateBody": "{\"Resources\":{}}",
                "roleArn": "arn:aws:iam::000000000000:role/iot-ca-registration",
            })),
            tags: None,
        },
        Form {
            label: "DEFAULT mode with a verification certificate and tags",
            common_name: "release-default-tagged",
            certificate_mode: Some(CERTIFICATE_MODE_DEFAULT),
            set_as_active: Some(false),
            allow_auto_registration: Some(false),
            registration_config: None,
            tags: Some(json!([{ "Key": "stage", "Value": "release" }])),
        },
        Form {
            label: "the mode left out, registered ACTIVE",
            common_name: "release-mode-absent",
            certificate_mode: None,
            set_as_active: Some(true),
            allow_auto_registration: None,
            registration_config: None,
            tags: None,
        },
    ]
}

/// RULE: a successful delete removes the record its id names, so the registry holds nothing
/// under that id afterwards — the reader and a second delete both miss it — and the id is
/// FREE: the same material registers again as a fresh record carrying the SECOND request's
/// members, where the repeat registration of still-held material is the documented collision.
#[tokio::test]
async fn a_deleted_ca_certificate_releases_its_id_for_a_fresh_registration() {
    let emulator = Emulator::new();

    for form in forms() {
        let label = form.label;
        let material = ca_certificate(form.common_name);
        let verification = verification_certificate(form.common_name);
        let certificate_id = fingerprint(&material);

        let registered = emulator
            .register_ca(&form.request(&material, &verification))
            .await;
        assert_eq!(
            (registered.status, registered.string("certificateId")),
            (200, Some(certificate_id.clone())),
            "case {label}: expected the registration to answer 200 with the material's own \
             fingerprint as certificateId, got {} body {}",
            registered.status,
            registered.text()
        );

        let described = emulator.describe_ca(&certificate_id).await;
        assert_eq!(
            (
                described.status,
                described.described_text("status"),
                described.described_text("autoRegistrationStatus"),
                described.described("customerVersion").cloned(),
            ),
            (
                200,
                Some(form.expected_status().to_string()),
                Some(form.expected_auto_registration().to_string()),
                Some(json!(FIRST_CERTIFICATE_CUSTOMER_VERSION)),
            ),
            "case {label}: expected the registered record to be readable as the request \
             resolved it, got {} body {}",
            described.status,
            described.text()
        );
        let first_generation = described
            .described_text("generationId")
            .unwrap_or_else(|| panic!("case {label}: a registered record reports a generationId"));

        // While the registry still HOLDS the material, a second registration of it is a
        // collision rather than a second record: the id is the material's own fingerprint.
        let collision = emulator
            .register_ca(&form.request(&material, &verification))
            .await;
        assert_eq!(
            (
                collision.status,
                collision.code(),
                collision.message(),
                collision.string("resourceId"),
            ),
            (
                409,
                "ResourceAlreadyExistsException".to_string(),
                already_registered(&certificate_id),
                Some(certificate_id.clone()),
            ),
            "case {label}: expected 409 ResourceAlreadyExistsException naming the held \
             record, got {} body {}",
            collision.status,
            collision.text()
        );

        // A record registered ACTIVE is deactivated first, which is what the delete's own
        // refusal tells the caller to do.
        if form.expected_status() == CA_CERTIFICATE_STATUS_ACTIVE {
            let refused = emulator.delete_ca(&certificate_id).await;
            assert_eq!(
                (refused.status, refused.code(), refused.message()),
                (
                    406,
                    "CertificateStateException".to_string(),
                    active_deletion_refusal(&certificate_id),
                ),
                "case {label}: expected 406 CertificateStateException, got {} body {}",
                refused.status,
                refused.text()
            );
            let deactivated = emulator
                .update_ca_status(&certificate_id, CA_CERTIFICATE_STATUS_INACTIVE)
                .await;
            assert_eq!(
                deactivated.status,
                200,
                "case {label}: expected the deactivation to answer 200, got {} body {}",
                deactivated.status,
                deactivated.text()
            );
        }

        let deleted = emulator.delete_ca(&certificate_id).await;
        assert_eq!(
            (deleted.status, deleted.body.clone()),
            (200, json!({})),
            "case {label}: expected the delete to answer an empty 200, got {} body {}",
            deleted.status,
            deleted.text()
        );

        for (reader, miss) in [
            ("DescribeCACertificate", emulator.describe_ca(&certificate_id).await),
            ("DeleteCACertificate", emulator.delete_ca(&certificate_id).await),
        ] {
            assert_eq!(
                (miss.status, miss.code(), miss.message()),
                (
                    404,
                    "ResourceNotFoundException".to_string(),
                    MISSING_CA_CERTIFICATE.to_string(),
                ),
                "case {label}: expected {reader} to miss the deleted record with 404 \
                 ResourceNotFoundException, got {} body {}",
                miss.status,
                miss.text()
            );
        }

        // The id is free, so the SAME material registers again — and the record it writes is
        // a fresh one resolved from THIS request (nothing named here is carried over from the
        // registration that was deleted).
        let reregistration = Registration {
            ca_certificate: material.clone(),
            verification_certificate: None,
            certificate_mode: Some(CERTIFICATE_MODE_SNI_ONLY),
            set_as_active: Some(false),
            allow_auto_registration: Some(true),
            registration_config: None,
            tags: None,
        };
        let reregistered = emulator.register_ca(&reregistration).await;
        assert_eq!(
            (reregistered.status, reregistered.string("certificateId")),
            (200, Some(certificate_id.clone())),
            "case {label}: expected the freed id to take the same material again, got {} \
             body {}",
            reregistered.status,
            reregistered.text()
        );

        let fresh = emulator.describe_ca(&certificate_id).await;
        assert_eq!(
            (
                fresh.status,
                fresh.described_text("status"),
                fresh.described_text("autoRegistrationStatus"),
                fresh.described_text("certificateMode"),
                fresh.described("customerVersion").cloned(),
                fresh.described("registrationConfig").cloned(),
            ),
            (
                200,
                Some(CA_CERTIFICATE_STATUS_INACTIVE.to_string()),
                Some(AUTO_REGISTRATION_ENABLE.to_string()),
                Some(CERTIFICATE_MODE_SNI_ONLY.to_string()),
                Some(json!(FIRST_CERTIFICATE_CUSTOMER_VERSION)),
                None,
            ),
            "case {label}: expected the re-registered record to report THIS request's \
             members at the first customer version, got {} body {}",
            fresh.status,
            fresh.text()
        );
        let second_generation = fresh
            .described_text("generationId")
            .unwrap_or_else(|| panic!("case {label}: a registered record reports a generationId"));
        assert_ne!(
            second_generation, first_generation,
            "case {label}: expected the re-registered record to carry its own generationId, \
             got the deleted record's {first_generation}"
        );

        // Clean up, so the next case's per-subject counting starts from the account the
        // case describes.
        assert_eq!(
            emulator.delete_ca(&certificate_id).await.status,
            200,
            "case {label}: expected the re-registered record to be deletable too"
        );
    }
}

/// RULE: the delete releases the record's place under the documented per-subject limit, so a
/// registration that limit had refused succeeds once one record under that subject is gone.
#[tokio::test]
async fn a_delete_frees_the_subject_slot_the_record_occupied() {
    let emulator = Emulator::new();
    // One CA subject, registered its documented number of times: every certificate carries
    // the same subject and its own key, so they are different material under one subject.
    let subject = "release-subject-ca";
    let mut registered: Vec<String> = Vec::new();
    for index in 0..MAX_CA_CERTIFICATES_PER_SUBJECT {
        let material = ca_certificate(subject);
        let reply = emulator
            .register_ca(&Registration::sni_only(&material))
            .await;
        assert_eq!(
            (reply.status, reply.string("certificateId")),
            (200, Some(fingerprint(&material))),
            "case registration {index} under one subject: expected 200, got {} body {}",
            reply.status,
            reply.text()
        );
        registered.push(fingerprint(&material));
    }

    // One past the limit is refused, and the material stays unregistered.
    let over_limit = ca_certificate(subject);
    let refused = emulator
        .register_ca(&Registration::sni_only(&over_limit))
        .await;
    assert_eq!(
        (refused.status, refused.code(), refused.message()),
        (
            410,
            "LimitExceededException".to_string(),
            subject_limit_refusal(),
        ),
        "case one past the per-subject limit: expected 410 LimitExceededException, got {} \
         body {}",
        refused.status,
        refused.text()
    );
    assert_eq!(
        emulator.describe_ca(&fingerprint(&over_limit)).await.status,
        404,
        "case one past the per-subject limit: a refused registration records nothing"
    );

    // Deleting one record under that subject frees its slot, so the same material registers.
    let released = registered.remove(0);
    assert_eq!(
        emulator.delete_ca(&released).await.status,
        200,
        "case freeing a slot: expected the delete of {released} to answer 200"
    );
    let admitted = emulator
        .register_ca(&Registration::sni_only(&over_limit))
        .await;
    assert_eq!(
        (admitted.status, admitted.string("certificateId")),
        (200, Some(fingerprint(&over_limit))),
        "case freeing a slot: expected the once-refused registration to succeed, got {} \
         body {}",
        admitted.status,
        admitted.text()
    );

    // And the records the delete did not name are all still there.
    for held in &registered {
        assert_eq!(
            emulator.describe_ca(held).await.status,
            200,
            "case freeing a slot: expected {held} to be untouched by the delete of {released}"
        );
    }
    assert_eq!(
        emulator.describe_ca(&released).await.status,
        404,
        "case freeing a slot: expected the deleted record to stay gone"
    );
}

/// RULE: the write is scoped to the one record the id names — the account's other CA
/// records, those under the same CA subject included, and the records of the separate device
/// certificate plane are left exactly as they were.
#[tokio::test]
async fn a_delete_removes_only_the_record_its_id_names() {
    let emulator = Emulator::new();

    // Two CA certificates under ONE subject and a third under another, so what is checked is
    // that the delete picked a record by id rather than by subject.
    let mut held: Vec<(&str, String, String)> = Vec::new();
    for (label, common_name) in [
        ("the deleted record", "scoped-shared-subject"),
        ("its subject sibling", "scoped-shared-subject"),
        ("a record under another subject", "scoped-other-subject"),
    ] {
        let material = ca_certificate(common_name);
        let reply = emulator
            .register_ca(&Registration::sni_only(&material))
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {label}: expected the registration to answer 200, got {} body {}",
            reply.status,
            reply.text()
        );
        let certificate_id = fingerprint(&material);
        let generation = emulator
            .describe_ca(&certificate_id)
            .await
            .described_text("generationId")
            .unwrap_or_else(|| panic!("case {label}: a registered record reports a generationId"));
        held.push((label, certificate_id, generation));
    }

    // A DEVICE certificate, which lives in the other certificate plane entirely.
    let issued = emulator.create_device_certificate().await;
    assert_eq!(
        issued.status,
        200,
        "expected CreateKeysAndCertificate to answer 200, got {} body {}",
        issued.status,
        issued.text()
    );
    let device_certificate_id = issued
        .string("certificateId")
        .expect("an issued device certificate reports a certificateId");

    let (deleted_label, deleted_id, _) = held.remove(0);
    assert_eq!(
        emulator.delete_ca(&deleted_id).await.status,
        200,
        "case {deleted_label}: expected the delete to answer 200"
    );

    for (label, certificate_id, generation) in &held {
        let described = emulator.describe_ca(certificate_id).await;
        assert_eq!(
            (
                described.status,
                described.described_text("certificateId"),
                described.described_text("generationId"),
                described.described("customerVersion").cloned(),
            ),
            (
                200,
                Some(certificate_id.clone()),
                Some(generation.clone()),
                Some(json!(FIRST_CERTIFICATE_CUSTOMER_VERSION)),
            ),
            "case {label}: expected the delete of {deleted_id} to leave it exactly as it \
             was, got {} body {}",
            described.status,
            described.text()
        );
    }

    let device = emulator
        .describe_device_certificate(&device_certificate_id)
        .await;
    assert_eq!(
        (device.status, device.described_text("certificateId")),
        (200, Some(device_certificate_id.clone())),
        "case the device plane: expected the delete of {deleted_id} to leave the device \
         certificate readable, got {} body {}",
        device.status,
        device.text()
    );
}
