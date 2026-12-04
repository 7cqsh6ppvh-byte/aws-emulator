// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the two paginated readers over the account's CA registry:
//! `ListCACertificates` (`GET /cacertificates`) and `ListCertificatesByCA`
//! (`GET /certificates-by-ca/{caCertificateId}`).
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! request signed for the `iot` signing name — so what is asserted is what an AWS SDK
//! client would see, not an internal function's return value.
//!
//! The rule under test: a paginated listing reports ONE PAGE of the records its store holds
//! AT THE TIME OF THE CALL, filtered by the filter members the request carries, in the
//! order the operation documents, each entry projected from the record the writes left, and
//! carries a continuation token only while records remain, which resumes that same listing
//! exactly once; the listing writes nothing. Here that means `ListCACertificates` reports
//! the CA certificates the registry holds as the modelled `CACertificate` —
//! `certificateArn`, `certificateId`, `status`, `creationDate` and no certificate material
//! (`smithy_query(query="shape",shape="CACertificate")`) — narrowed to the CAs whose
//! registration configuration names the `templateName` the request asks for, and
//! `ListCertificatesByCA` reports "all registered device certificate that were signed by
//! this CA certificate" as the modelled `Certificate`; both are ordered by creation date,
//! ascending when `ascendingOrder` is true and descending otherwise, with at most `pageSize`
//! entries per page and the documented default page size of 25 when the request names none
//! (`smithy_query(query="operation",operation="ListCACertificates")`).
//!
//! Because the registry is what these listings report, they are also where a write to it
//! becomes observable: a `UpdateCACertificate` that deactivates a CA is reported by the next
//! listing as `INACTIVE`, and a `DeleteCACertificate` takes its CA out of the listing
//! altogether — the same stored record `DescribeCACertificate` projects, so the two readers
//! cannot drift.
//!
//! Each table spans what the rule generalises over rather than one recorded request: the
//! three forms `ascendingOrder` takes on the wire (absent — the modelled `default false` —
//! explicitly false, explicitly true), page sizes from one to past the number of records
//! held plus the modelled maximum, the number of records held from none upward, both
//! `CertificateMode`s a CA is registered in, both `CACertificateStatus`es a record carries,
//! a registration configuration naming a template and one naming none, and ids the registry
//! holds nothing under.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::state::{
    CA_CERTIFICATE_STATUS_ACTIVE, CA_CERTIFICATE_STATUS_INACTIVE, CERTIFICATE_MODE_DEFAULT,
    CERTIFICATE_MODE_SNI_ONLY, DEFAULT_CERTIFICATE_PAGE_SIZE, MAX_LIST_PAGE_SIZE,
};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::device_certificate_registration::Authority;

/// The account id every emulated ARN carries (`emulator_server::EMULATOR_ACCOUNT_ID`).
const ACCOUNT_ID: &str = "000000000000";
/// The region the harness signs for.
const REGION: &str = "us-east-1";

/// The members the modelled `CACertificate` carries, and no others
/// (`smithy_query(query="shape",shape="CACertificate")`).
const CA_CERTIFICATE_MEMBERS: [&str; 4] =
    ["certificateArn", "certificateId", "status", "creationDate"];

/// A SigV4 `Authorization` header whose credential scope names the `iot` signing name: the
/// scope is how the router picks the claiming service, and how the service picks the region
/// its ARNs are scoped to. The signature itself is never checked here — the harness turns
/// request authentication off, exactly as an unauthenticated emulator runs.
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
    /// A string member of the body, or `None` when it is absent or not a string.
    fn text(&self, name: &str) -> Option<String> {
        self.body
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// The reported `certificates` list, or `None` when the body carries no list.
    fn certificates(&self) -> Option<&Vec<Value>> {
        self.body.get("certificates").and_then(Value::as_array)
    }

    /// The `certificateId`s the page reports, in the order it reports them.
    fn reported_ids(&self) -> Vec<String> {
        self.certificates()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| {
                        entry
                            .get("certificateId")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The entry the page reports for `certificate_id`, when it reports one.
    fn entry(&self, certificate_id: &str) -> Option<&Value> {
        self.certificates()?.iter().find(|entry| {
            entry.get("certificateId").and_then(Value::as_str) == Some(certificate_id)
        })
    }

    /// The `nextMarker` the page carries, when it carries one.
    fn next_marker(&self) -> Option<String> {
        self.text("nextMarker")
    }

    /// A member of the reported `CACertificateDescription`, which is what a listing entry is
    /// projected from.
    fn described(&self, name: &str) -> Option<&Value> {
        self.body
            .get("certificateDescription")
            .and_then(|description| description.get(name))
    }
}

/// One CA certificate the registry holds, as the registration and `DescribeCACertificate`
/// report it.
#[derive(Debug, Clone)]
struct RegisteredCa {
    certificate_id: String,
    /// The `creationDate` `DescribeCACertificate` reports, which is the ordering key of the
    /// CA listing.
    creation_date: f64,
}

/// One `RegisterCACertificate` request, as a case names it.
struct CaRegistration {
    /// The CA subject field the material certifies under: distinct per case, because one
    /// subject is registered at most ten times per account.
    subject: &'static str,
    /// `certificateMode` — a `DEFAULT` registration carries a verification certificate and
    /// an `SNI_ONLY` one must not, which is the rule `RegisterCACertificate` documents.
    mode: &'static str,
    /// `setAsActive` — "specifies if the CA certificate is set to active".
    set_as_active: bool,
    /// `registrationConfig.templateName` — "The name of the provisioning template", absent
    /// when the registration names no configuration.
    template_name: Option<&'static str>,
}

impl CaRegistration {
    /// The shortest registration a case needs: `SNI_ONLY`, active, configuring nothing.
    fn active(subject: &'static str) -> Self {
        Self {
            subject,
            mode: CERTIFICATE_MODE_SNI_ONLY,
            set_as_active: true,
            template_name: None,
        }
    }

    fn in_mode(mut self, mode: &'static str) -> Self {
        self.mode = mode;
        self
    }

    fn inactive(mut self) -> Self {
        self.set_as_active = false;
        self
    }

    fn provisioning_through(mut self, template_name: &'static str) -> Self {
        self.template_name = Some(template_name);
        self
    }

    /// The status the record carries once registered, which is what both readers report.
    fn expected_status(&self) -> &'static str {
        if self.set_as_active {
            CA_CERTIFICATE_STATUS_ACTIVE
        } else {
            CA_CERTIFICATE_STATUS_INACTIVE
        }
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

    /// `RegisterCACertificate`: `POST /cacertificate`, with `setAsActive` bound as an
    /// `@httpQuery` parameter and everything else in the body. The record is read back
    /// through `DescribeCACertificate`, so the ordering key a case compares against is the
    /// one the service reports rather than one the test invents.
    async fn register_ca(&self, registration: &CaRegistration) -> RegisteredCa {
        let authority = Authority::new(registration.subject);
        let mut body = json!({
            "caCertificate": authority.pem(),
            "certificateMode": registration.mode,
        });
        if registration.mode == CERTIFICATE_MODE_DEFAULT {
            // "If certificateMode is SNI_ONLY, the verificationCertificate field must be
            // empty" — a `DEFAULT` registration carries one
            // (`RegisterCACertificate$verificationCertificate`).
            body["verificationCertificate"] =
                json!(authority.signed_device_certificate("verification.example.com", 2020, 2040));
        }
        if let Some(template_name) = registration.template_name {
            body["registrationConfig"] = json!({ "templateName": template_name });
        }
        let path = format!(
            "/cacertificate?setAsActive={}",
            registration.set_as_active
        );
        let registered = self.call("POST", &path, Some(&body)).await;
        let label = registration.subject;
        assert_eq!(
            registered.status, 200,
            "case {label:?}: RegisterCACertificate must succeed, got {registered:?}"
        );
        let certificate_id = registered.text("certificateId").unwrap_or_else(|| {
            panic!("case {label:?}: the registration must report a certificateId, got {registered:?}")
        });
        let described = self.describe_ca(&certificate_id).await;
        let creation_date = described
            .described("creationDate")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| {
                panic!(
                    "case {label:?}: DescribeCACertificate must report a creationDate, \
                     got {described:?}"
                )
            });
        RegisteredCa {
            certificate_id,
            creation_date,
        }
    }

    /// `DescribeCACertificate`: `GET /cacertificate/{certificateId}`.
    async fn describe_ca(&self, certificate_id: &str) -> Reply {
        self.call("GET", &format!("/cacertificate/{certificate_id}"), None)
            .await
    }

    /// `UpdateCACertificate`: `PUT /cacertificate/{certificateId}?newStatus=…`.
    async fn update_ca(&self, certificate_id: &str, new_status: &str) -> Reply {
        self.call(
            "PUT",
            &format!("/cacertificate/{certificate_id}?newStatus={new_status}"),
            None,
        )
        .await
    }

    /// `DeleteCACertificate`: `DELETE /cacertificate/{certificateId}`.
    async fn delete_ca(&self, certificate_id: &str) -> Reply {
        self.call("DELETE", &format!("/cacertificate/{certificate_id}"), None)
            .await
    }

    /// `RegisterCertificate`: `POST /certificate/register`, naming the registered CA that
    /// signed the device certificate.
    async fn register_device(&self, certificate_pem: &str, ca_certificate_pem: &str) -> String {
        let body = json!({
            "certificatePem": certificate_pem,
            "caCertificatePem": ca_certificate_pem,
            "status": "ACTIVE",
        });
        let registered = self.call("POST", "/certificate/register", Some(&body)).await;
        assert_eq!(
            registered.status, 200,
            "RegisterCertificate must succeed, got {registered:?}"
        );
        registered
            .text("certificateId")
            .unwrap_or_else(|| panic!("the registration must report a certificateId, got {registered:?}"))
    }

    /// `CreateKeysAndCertificate`: `POST /keys-and-certificate` — a certificate this service
    /// issues, which no registered CA signed.
    async fn issue_device(&self) -> String {
        let created = self
            .call("POST", "/keys-and-certificate?setAsActive=true", None)
            .await;
        assert_eq!(
            created.status, 200,
            "CreateKeysAndCertificate must succeed, got {created:?}"
        );
        created
            .text("certificateId")
            .unwrap_or_else(|| panic!("the create must report a certificateId, got {created:?}"))
    }

    /// `DescribeCertificate`: `GET /certificates/{certificateId}`.
    async fn describe_device(&self, certificate_id: &str) -> Reply {
        self.call("GET", &format!("/certificates/{certificate_id}"), None)
            .await
    }

    /// `ListCACertificates`: `GET /cacertificates`, with every input member bound as an
    /// `@httpQuery` parameter (`ascendingOrder` under the wire name `isAscendingOrder`).
    async fn list_cas(
        &self,
        order: Order,
        page_size: Option<i32>,
        marker: Option<&str>,
        template_name: Option<&str>,
    ) -> Reply {
        let mut query: Vec<String> = Vec::new();
        if let Some(ascending) = order.wire_value() {
            query.push(format!("isAscendingOrder={ascending}"));
        }
        if let Some(page_size) = page_size {
            query.push(format!("pageSize={page_size}"));
        }
        if let Some(marker) = marker {
            query.push(format!("marker={marker}"));
        }
        if let Some(template_name) = template_name {
            query.push(format!("templateName={template_name}"));
        }
        let path = if query.is_empty() {
            "/cacertificates".to_string()
        } else {
            format!("/cacertificates?{}", query.join("&"))
        };
        self.call("GET", &path, None).await
    }

    /// `ListCertificatesByCA`: `GET /certificates-by-ca/{caCertificateId}`.
    async fn list_by_ca(
        &self,
        ca_certificate_id: &str,
        order: Order,
        page_size: Option<i32>,
        marker: Option<&str>,
    ) -> Reply {
        let mut query: Vec<String> = Vec::new();
        if let Some(ascending) = order.wire_value() {
            query.push(format!("isAscendingOrder={ascending}"));
        }
        if let Some(page_size) = page_size {
            query.push(format!("pageSize={page_size}"));
        }
        if let Some(marker) = marker {
            query.push(format!("marker={marker}"));
        }
        let path = if query.is_empty() {
            format!("/certificates-by-ca/{ca_certificate_id}")
        } else {
            format!("/certificates-by-ca/{ca_certificate_id}?{}", query.join("&"))
        };
        self.call("GET", &path, None).await
    }

    /// Every page of one CA listing, walked to exhaustion: the ids in the order they were
    /// reported, and the length of each page. The deadline is the number of pages, not a
    /// clock: a listing of `held` records at `page_size` each cannot take more than
    /// `held + 1` pages, so a pager that fails to advance is caught instead of looping.
    async fn walk_cas(
        &self,
        order: Order,
        page_size: Option<i32>,
        held: usize,
    ) -> (Vec<String>, Vec<usize>) {
        let label = order.label();
        let mut ids: Vec<String> = Vec::new();
        let mut page_lengths: Vec<usize> = Vec::new();
        let mut marker: Option<String> = None;
        for page_number in 0..=held.saturating_add(1) {
            let page = self.list_cas(order, page_size, marker.as_deref(), None).await;
            assert_eq!(
                page.status, 200,
                "case {label:?} pageSize={page_size:?} page {page_number}: the listing must \
                 succeed, got {page:?}"
            );
            let reported = page.reported_ids();
            page_lengths.push(reported.len());
            ids.extend(reported);
            marker = page.next_marker();
            if marker.is_none() {
                return (ids, page_lengths);
            }
        }
        panic!(
            "case {label:?} pageSize={page_size:?}: the listing never ran out of pages over \
             {held} CA certificates, reported {ids:?}"
        );
    }

    /// The same walk over one CA's device certificates.
    async fn walk_by_ca(
        &self,
        ca_certificate_id: &str,
        order: Order,
        page_size: Option<i32>,
        held: usize,
    ) -> Vec<String> {
        let label = order.label();
        let mut ids: Vec<String> = Vec::new();
        let mut marker: Option<String> = None;
        for page_number in 0..=held.saturating_add(1) {
            let page = self
                .list_by_ca(ca_certificate_id, order, page_size, marker.as_deref())
                .await;
            assert_eq!(
                page.status, 200,
                "case {label:?} pageSize={page_size:?} page {page_number}: the listing must \
                 succeed, got {page:?}"
            );
            ids.extend(page.reported_ids());
            marker = page.next_marker();
            if marker.is_none() {
                return ids;
            }
        }
        panic!(
            "case {label:?} pageSize={page_size:?}: the listing never ran out of pages over \
             {held} certificates, reported {ids:?}"
        );
    }
}

/// The three forms `ascendingOrder` takes on the wire, and the order each one asks for.
#[derive(Debug, Clone, Copy)]
enum Order {
    /// The member is absent: the modelled `default false`, so descending.
    Absent,
    /// `isAscendingOrder=false`.
    Descending,
    /// `isAscendingOrder=true`.
    Ascending,
}

impl Order {
    fn wire_value(self) -> Option<bool> {
        match self {
            Self::Absent => None,
            Self::Descending => Some(false),
            Self::Ascending => Some(true),
        }
    }

    fn is_ascending(self) -> bool {
        matches!(self, Self::Ascending)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Absent => "no isAscendingOrder",
            Self::Descending => "isAscendingOrder=false",
            Self::Ascending => "isAscendingOrder=true",
        }
    }
}

/// The three forms, as a table every ordering case runs over.
const ORDERS: [Order; 3] = [Order::Absent, Order::Descending, Order::Ascending];

/// The ids `held` must be reported in, in `order`: the creation date decides the order and
/// `ascendingOrder` its direction. The `certificateId` only makes that order total — it
/// breaks a tie between two records created in the same instant, the same way in both
/// directions — so it is compared ascending whichever direction the listing runs.
fn expected_ids(held: &[RegisteredCa], order: Order) -> Vec<String> {
    let mut sorted = held.to_vec();
    sorted.sort_by(|left, right| {
        let by_creation_date = if order.is_ascending() {
            left.creation_date.total_cmp(&right.creation_date)
        } else {
            right.creation_date.total_cmp(&left.creation_date)
        };
        by_creation_date.then_with(|| left.certificate_id.cmp(&right.certificate_id))
    });
    sorted
        .into_iter()
        .map(|certificate| certificate.certificate_id)
        .collect()
}

/// A well-formed `certificateId` the account holds nothing under: the modelled `length
/// 64..64, pattern ^(0x)?[a-fA-F0-9]+$`.
fn unregistered_id(seed: &str) -> String {
    format!("{seed:f>64}")
}

/// RULE: `ListCACertificates` reports every CA certificate the registry holds, each entry
/// projected from the stored record `DescribeCACertificate` reports, in creation-date order
/// in the direction the request asks for.
#[tokio::test]
async fn the_ca_listing_projects_every_registered_ca_in_the_documented_order() {
    let emulator = Emulator::new();
    let registrations = [
        CaRegistration::active("listing-sni-active.example.com"),
        CaRegistration::active("listing-sni-inactive.example.com").inactive(),
        CaRegistration::active("listing-default-active.example.com")
            .in_mode(CERTIFICATE_MODE_DEFAULT),
        CaRegistration::active("listing-configured.example.com")
            .provisioning_through("ListingTemplate"),
    ];
    let mut held: Vec<RegisteredCa> = Vec::new();
    for registration in &registrations {
        held.push(emulator.register_ca(registration).await);
    }

    for order in ORDERS {
        let label = order.label();
        let page = emulator.list_cas(order, None, None, None).await;
        assert_eq!(
            page.status, 200,
            "case {label:?}: the listing must succeed, got {page:?}"
        );
        assert_eq!(
            page.reported_ids(),
            expected_ids(&held, order),
            "case {label:?}: expected the CA certificates in creation-date order, got {page:?}"
        );
        // Four records fit inside the default page, so nothing remains.
        assert!(
            page.next_marker().is_none(),
            "case {label:?}: a listing that returned every record carries no nextMarker, \
             got {page:?}"
        );
    }

    // Each entry is the stored record's projection: the identity, the status and the
    // creation date the reader of ONE CA certificate reports, and no certificate material.
    let page = emulator.list_cas(Order::Ascending, None, None, None).await;
    for (registration, certificate) in registrations.iter().zip(&held) {
        let label = registration.subject;
        let entry = page.entry(&certificate.certificate_id).unwrap_or_else(|| {
            panic!("case {label:?}: the listing must report the registered CA, got {page:?}")
        });
        let described = emulator.describe_ca(&certificate.certificate_id).await;
        assert_eq!(
            entry.get("certificateArn").and_then(Value::as_str),
            Some(
                format!(
                    "arn:aws:iot:{REGION}:{ACCOUNT_ID}:cacert/{}",
                    certificate.certificate_id
                )
                .as_str()
            ),
            "case {label:?}: expected the CA certificate's ARN, got {entry:?}"
        );
        assert_eq!(
            entry.get("status").and_then(Value::as_str),
            Some(registration.expected_status()),
            "case {label:?}: expected status {:?}, got {entry:?}",
            registration.expected_status()
        );
        assert_eq!(
            entry.get("status"),
            described.described("status"),
            "case {label:?}: the listing and the reader of one CA must report one status, \
             got {entry:?} against {described:?}"
        );
        assert_eq!(
            entry.get("creationDate").and_then(Value::as_f64),
            Some(certificate.creation_date),
            "case {label:?}: expected the creationDate DescribeCACertificate reports ({}), \
             got {entry:?}",
            certificate.creation_date
        );
        let reported: BTreeSet<&str> = entry
            .as_object()
            .unwrap_or_else(|| panic!("case {label:?}: an entry is an object, got {entry:?}"))
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            reported,
            CA_CERTIFICATE_MEMBERS.into_iter().collect::<BTreeSet<_>>(),
            "case {label:?}: a listing reports the modelled CACertificate and no more, \
             got {entry:?}"
        );
    }
}

/// RULE: paging walks the listing's order exactly once, at most `pageSize` entries a page
/// and the documented default when the request names none, and carries a `nextMarker` only
/// while records remain.
#[tokio::test]
async fn paging_the_ca_listing_walks_its_order_exactly_once() {
    let emulator = Emulator::new();
    let subjects = [
        "paging-one.example.com",
        "paging-two.example.com",
        "paging-three.example.com",
        "paging-four.example.com",
    ];
    let mut held: Vec<RegisteredCa> = Vec::new();
    for subject in subjects {
        held.push(emulator.register_ca(&CaRegistration::active(subject)).await);
    }

    // Page sizes from one to past the number held, the modelled maximum, and none at all.
    let page_sizes = [
        None,
        Some(1),
        Some(2),
        Some(3),
        Some(4),
        Some(5),
        Some(MAX_LIST_PAGE_SIZE),
    ];
    for order in ORDERS {
        for page_size in page_sizes {
            let label = order.label();
            let (ids, page_lengths) = emulator.walk_cas(order, page_size, held.len()).await;
            assert_eq!(
                ids,
                expected_ids(&held, order),
                "case {label:?} pageSize={page_size:?}: paging must walk the listing's order \
                 exactly once, got pages of {page_lengths:?}"
            );
            let bound = page_size.unwrap_or(DEFAULT_CERTIFICATE_PAGE_SIZE) as usize;
            for (page_number, length) in page_lengths.iter().enumerate() {
                assert!(
                    *length <= bound,
                    "case {label:?} pageSize={page_size:?} page {page_number}: expected at \
                     most {bound} entries, got {length}"
                );
            }
        }
    }
}

/// RULE: a continuation token resumes the listing that issued it and no other — a marker
/// from a listing running the other way, or filtered by another template, or one no listing
/// issued, is `InvalidRequestException` (400) rather than a page of a different listing.
#[tokio::test]
async fn a_marker_another_ca_listing_issued_is_refused() {
    let emulator = Emulator::new();
    for subject in ["marker-one.example.com", "marker-two.example.com"] {
        emulator.register_ca(&CaRegistration::active(subject)).await;
    }
    emulator
        .register_ca(
            &CaRegistration::active("marker-configured.example.com")
                .provisioning_through("MarkerTemplate"),
        )
        .await;

    let descending = emulator
        .list_cas(Order::Descending, Some(1), None, None)
        .await;
    let descending_marker = descending.next_marker().unwrap_or_else(|| {
        panic!("records remain after the first page, so a nextMarker is due, got {descending:?}")
    });
    let filtered = emulator
        .list_cas(Order::Descending, Some(1), None, Some("MarkerTemplate"))
        .await;

    let cases: Vec<(&str, Order, Option<&str>, String)> = vec![
        (
            "a descending marker read by the ascending listing",
            Order::Ascending,
            None,
            descending_marker.clone(),
        ),
        (
            "a marker of the unfiltered listing read by the filtered one",
            Order::Descending,
            Some("MarkerTemplate"),
            descending_marker.clone(),
        ),
        (
            "a marker no listing issued",
            Order::Descending,
            None,
            "0123456789abcdef".to_string(),
        ),
    ];
    for (label, order, template_name, marker) in cases {
        let refused = emulator
            .list_cas(order, Some(1), Some(&marker), template_name)
            .await;
        assert_eq!(
            refused.status, 400,
            "case {label:?}: expected the marker to be refused 400, got {refused:?}"
        );
        assert_eq!(
            refused.error_code.as_deref(),
            Some("InvalidRequestException:http://iot.amazonaws.com/doc/2015-10-02/"),
            "case {label:?}: expected InvalidRequestException, got {refused:?}"
        );
        assert!(
            refused.certificates().is_none(),
            "case {label:?}: a refusal carries no certificates, got {refused:?}"
        );
    }

    // The filtered listing reported only its own CA, and the refusals wrote nothing.
    assert_eq!(
        filtered.reported_ids().len(),
        1,
        "the filtered listing reports the one CA that names the template, got {filtered:?}"
    );
    let page = emulator.list_cas(Order::Ascending, None, None, None).await;
    assert_eq!(
        page.reported_ids().len(),
        3,
        "the refused markers must leave the registry untouched, got {page:?}"
    );
}

/// RULE: `templateName` narrows the listing to the CA certificates whose own registration
/// configuration names that provisioning template, and a name no CA names reports an empty
/// listing rather than every CA or a refusal.
#[tokio::test]
async fn the_ca_listing_reports_only_the_cas_the_template_filter_names() {
    let emulator = Emulator::new();
    let first = emulator
        .register_ca(
            &CaRegistration::active("filter-first.example.com").provisioning_through("JitpOne"),
        )
        .await;
    let second = emulator
        .register_ca(
            &CaRegistration::active("filter-second.example.com")
                .inactive()
                .provisioning_through("JitpOne"),
        )
        .await;
    let other = emulator
        .register_ca(
            &CaRegistration::active("filter-other.example.com").provisioning_through("JitpTwo"),
        )
        .await;
    let unconfigured = emulator
        .register_ca(&CaRegistration::active("filter-none.example.com"))
        .await;

    let cases: Vec<(&str, Option<&str>, Vec<&RegisteredCa>)> = vec![
        (
            "no templateName",
            None,
            vec![&first, &second, &other, &unconfigured],
        ),
        ("templateName=JitpOne", Some("JitpOne"), vec![&first, &second]),
        ("templateName=JitpTwo", Some("JitpTwo"), vec![&other]),
        ("a template no CA names", Some("JitpMissing"), Vec::new()),
    ];
    for (label, template_name, expected) in cases {
        let page = emulator
            .list_cas(Order::Ascending, None, None, template_name)
            .await;
        assert_eq!(
            page.status, 200,
            "case {label:?}: the listing must succeed, got {page:?}"
        );
        let held: Vec<RegisteredCa> = expected.into_iter().cloned().collect();
        assert_eq!(
            page.reported_ids(),
            expected_ids(&held, Order::Ascending),
            "case {label:?}: expected the CAs the filter names, got {page:?}"
        );
        assert!(
            page.next_marker().is_none(),
            "case {label:?}: a listing that returned every matching record carries no \
             nextMarker, got {page:?}"
        );
    }
}

/// RULE: the listing reports the registry as the writes left it — a deactivated CA is
/// reported `INACTIVE`, a deleted one is not reported at all, and the records around it are
/// untouched.
#[tokio::test]
async fn the_ca_listing_follows_the_registry_through_an_update_and_a_delete() {
    let emulator = Emulator::new();
    let moved = emulator
        .register_ca(&CaRegistration::active("registry-moved.example.com"))
        .await;
    let kept = emulator
        .register_ca(&CaRegistration::active("registry-kept.example.com"))
        .await;

    for certificate in [&moved, &kept] {
        let entry = {
            let page = emulator.list_cas(Order::Ascending, None, None, None).await;
            page.entry(&certificate.certificate_id).cloned()
        };
        assert_eq!(
            entry
                .as_ref()
                .and_then(|entry| entry.get("status"))
                .and_then(Value::as_str),
            Some(CA_CERTIFICATE_STATUS_ACTIVE),
            "case {:?}: a CA registered with setAsActive is listed ACTIVE, got {entry:?}",
            certificate.certificate_id
        );
    }

    // The deactivation the caller asked for is what the next listing reports.
    let updated = emulator
        .update_ca(&moved.certificate_id, CA_CERTIFICATE_STATUS_INACTIVE)
        .await;
    assert_eq!(
        updated.status, 200,
        "UpdateCACertificate must succeed, got {updated:?}"
    );
    let page = emulator.list_cas(Order::Ascending, None, None, None).await;
    assert_eq!(
        page.entry(&moved.certificate_id)
            .and_then(|entry| entry.get("status"))
            .and_then(Value::as_str),
        Some(CA_CERTIFICATE_STATUS_INACTIVE),
        "the listing must report the status the update left, got {page:?}"
    );
    assert_eq!(
        page.entry(&kept.certificate_id)
            .and_then(|entry| entry.get("status"))
            .and_then(Value::as_str),
        Some(CA_CERTIFICATE_STATUS_ACTIVE),
        "a write to one record leaves the others as they stand, got {page:?}"
    );

    // A deleted CA is gone from the listing, as it is gone from every other read.
    let deleted = emulator.delete_ca(&moved.certificate_id).await;
    assert_eq!(
        deleted.status, 200,
        "DeleteCACertificate must succeed on a deactivated CA, got {deleted:?}"
    );
    let page = emulator.list_cas(Order::Ascending, None, None, None).await;
    assert_eq!(
        page.reported_ids(),
        vec![kept.certificate_id.clone()],
        "a deleted CA certificate is no longer listed, got {page:?}"
    );
    let read = emulator.describe_ca(&moved.certificate_id).await;
    assert_eq!(
        read.status, 404,
        "the reader of one CA certificate agrees with the listing, got {read:?}"
    );
}

/// RULE: `ListCertificatesByCA` reports the device certificates the account records as
/// signed by the CA the request names and no others, projected from the stored record
/// `DescribeCertificate` reports, and an id nothing was signed under reports an empty
/// listing.
#[tokio::test]
async fn certificates_by_ca_reports_the_device_certificates_that_ca_signed() {
    let emulator = Emulator::new();
    let sni_authority = Authority::new("by-ca-sni.example.com");
    let default_authority = Authority::new("by-ca-default.example.com");

    // Two CAs, one in each `CertificateMode`, registered through the wire path a caller
    // uses: a device certificate is recorded in the same mode as the CA that signed it, so
    // the two modes are what the entry's `certificateMode` member generalises over.
    let sni_ca = register_authority(&emulator, &sni_authority, CERTIFICATE_MODE_SNI_ONLY).await;
    let default_ca =
        register_authority(&emulator, &default_authority, CERTIFICATE_MODE_DEFAULT).await;

    let mut signed_by_sni: Vec<String> = Vec::new();
    for device in ["sni-device-one", "sni-device-two"] {
        let pem = sni_authority.signed_device_certificate(device, 2020, 2040);
        signed_by_sni.push(emulator.register_device(&pem, &sni_authority.pem()).await);
    }
    let signed_by_default = emulator
        .register_device(
            &default_authority.signed_device_certificate("default-device", 2021, 2041),
            &default_authority.pem(),
        )
        .await;
    // A certificate this service issued itself: no registered CA signed it, so it belongs to
    // neither listing.
    let unsigned = emulator.issue_device().await;

    let cases: Vec<(&str, String, Vec<String>, Option<&str>)> = vec![
        (
            "the SNI_ONLY CA",
            sni_ca.clone(),
            signed_by_sni.clone(),
            Some(CERTIFICATE_MODE_SNI_ONLY),
        ),
        (
            "the DEFAULT CA",
            default_ca.clone(),
            vec![signed_by_default.clone()],
            None,
        ),
        (
            "an id no certificate was signed under",
            unregistered_id("a"),
            Vec::new(),
            None,
        ),
        (
            "a device certificate's own id, which signed nothing",
            unsigned.clone(),
            Vec::new(),
            None,
        ),
    ];
    for (label, ca_certificate_id, expected, listed_mode) in cases {
        let page = emulator
            .list_by_ca(&ca_certificate_id, Order::Ascending, None, None)
            .await;
        assert_eq!(
            page.status, 200,
            "case {label:?}: the listing must succeed, got {page:?}"
        );
        let mut reported = page.reported_ids();
        reported.sort();
        let mut wanted = expected.clone();
        wanted.sort();
        assert_eq!(
            reported, wanted,
            "case {label:?}: expected the certificates that CA signed, got {page:?}"
        );
        assert!(
            page.next_marker().is_none(),
            "case {label:?}: a listing that returned every matching record carries no \
             nextMarker, got {page:?}"
        );
        for certificate_id in &expected {
            let entry = page.entry(certificate_id).unwrap_or_else(|| {
                panic!("case {label:?}: the listing must report {certificate_id:?}, got {page:?}")
            });
            let described = emulator.describe_device(certificate_id).await;
            assert_eq!(
                entry.get("certificateArn").and_then(Value::as_str),
                Some(format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:cert/{certificate_id}").as_str()),
                "case {label:?}: expected the certificate's ARN, got {entry:?}"
            );
            assert_eq!(
                entry.get("status"),
                described.described("status"),
                "case {label:?}: the listing and the reader of one certificate must report \
                 one status, got {entry:?} against {described:?}"
            );
            assert_eq!(
                entry.get("certificateMode").and_then(Value::as_str),
                listed_mode,
                "case {label:?}: expected the listing to report certificateMode \
                 {listed_mode:?}, got {entry:?}"
            );
            assert!(
                entry.get("certificatePem").is_none(),
                "case {label:?}: a listing hands out no certificate material, got {entry:?}"
            );
        }
    }

    // Paging the CA's own listing walks its records exactly once, in both directions.
    for order in ORDERS {
        let mut walked = emulator
            .walk_by_ca(&sni_ca, order, Some(1), signed_by_sni.len())
            .await;
        walked.sort();
        let mut wanted = signed_by_sni.clone();
        wanted.sort();
        assert_eq!(
            walked,
            wanted,
            "case {:?}: paging must walk the CA's certificates exactly once",
            order.label()
        );
    }
}

/// RULE: a read changes nothing a later caller sees — two identical listings of an untouched
/// registry report the same page, and the readers of one record agree with them.
#[tokio::test]
async fn listing_the_ca_registry_changes_nothing_a_later_caller_sees() {
    let emulator = Emulator::new();
    let held = emulator
        .register_ca(&CaRegistration::active("repeat-read.example.com"))
        .await;
    let before = emulator.describe_ca(&held.certificate_id).await;

    let first = emulator.list_cas(Order::Ascending, None, None, None).await;
    let second = emulator.list_cas(Order::Ascending, None, None, None).await;
    assert_eq!(
        first.body, second.body,
        "case {:?}: two listings of an untouched registry report one page, got {first:?} \
         against {second:?}",
        held.certificate_id
    );

    let after = emulator.describe_ca(&held.certificate_id).await;
    assert_eq!(
        before.body, after.body,
        "case {:?}: listing a registry leaves its records as they stand, got {before:?} \
         against {after:?}",
        held.certificate_id
    );
    let by_ca = emulator
        .list_by_ca(&held.certificate_id, Order::Ascending, None, None)
        .await;
    assert_eq!(
        by_ca.reported_ids(),
        Vec::<String>::new(),
        "case {:?}: a CA that signed nothing lists nothing, got {by_ca:?}",
        held.certificate_id
    );
}

/// `RegisterCACertificate` for material a case already generated, which is what lets the
/// case sign device certificates with the same authority it registered.
async fn register_authority(emulator: &Emulator, authority: &Authority, mode: &str) -> String {
    let mut body = json!({
        "caCertificate": authority.pem(),
        "certificateMode": mode,
    });
    if mode == CERTIFICATE_MODE_DEFAULT {
        body["verificationCertificate"] =
            json!(authority.signed_device_certificate("verification.example.com", 2020, 2040));
    }
    let registered = emulator
        .call("POST", "/cacertificate?setAsActive=true", Some(&body))
        .await;
    assert_eq!(
        registered.status, 200,
        "case {mode:?}: RegisterCACertificate must succeed, got {registered:?}"
    );
    registered.text("certificateId").unwrap_or_else(|| {
        panic!("case {mode:?}: the registration must report a certificateId, got {registered:?}")
    })
}
