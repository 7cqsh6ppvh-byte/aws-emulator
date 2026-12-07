// SPDX-License-Identifier: CC0-1.0

//! The one harness the report suites drive the artifact emulator through.
//!
//! Every suite goes over the router, so each case exercises routing, deserialization,
//! the handler, the persisted state and serialization — the same path a client takes.
//! The request helpers and the expected catalog live here rather than in one suite, so
//! two suites cannot disagree about what the service publishes.
//!
//! `report_workflow.rs` and `report_projection.rs` use it. The crate's other suites still
//! carry their own copies of the router bootstrap: each covers another resource and they
//! are being changed concurrently by other issues, so they are left to migrate with their
//! next edit rather than be rewritten from under their owners here. (No list of them is
//! kept here, so this comment cannot rot as suites are added or migrated — `tests/all.rs`
//! is the register.)

// Each suite uses the part of the harness its own rules need; an item no suite has
// reached yet is still part of the contract this file states.
#![allow(dead_code)]

use std::sync::Arc;

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use bytes::Bytes;
use serde_json::Value;
use service_com_amazonaws_artifact_artifact::EmulatedService;
use service_common::date_time_json::{date_time_text_with, FractionalSeconds};
use smithy_server_runtime::MultiServiceRouter;

/// Assert one `TimestampAttribute` member's wire form and answer the instant it names.
///
/// The ONE date-time FORM assertion of this crate's suites — the form is one service-wide
/// rule, so a suite checking a member's wire form builds on this rather than on a copy of
/// it: a JSON STRING (never restJson1's default epoch-seconds number) closed by `Z` that
/// the `date-time` format parses, and in one of this service's renderings of the instant it
/// names.
///
/// The WIDTH of the fractional-seconds component is not settled here, because it is not one
/// value service-wide: this service reports an instant it names itself at millisecond
/// precision (three digits, an instant on the second included) and a published
/// reporting-period boundary at the width the report that states it carries
/// (`crate::report_period_fraction`). Both are renderings of the instant the member names
/// — what this rejects is text that is neither, i.e. a rendering of some other instant or
/// of none. A suite that knows which record a member belongs to asserts that record's width
/// on top of this.
///
/// A suite's own extra expectations about the instant are asserted by the suite, over the
/// value this hands back.
pub fn assert_rendered_date_time(case: &str, member: &str, value: &Value) -> DateTime {
    assert!(
        !value.is_number(),
        "case {case:?}: {member} targets TimestampAttribute (@timestampFormat date-time), so it \
         must be an RFC 3339 string and never an epoch-seconds number, got {value:?}"
    );
    let text = value.as_str().unwrap_or_else(|| {
        panic!("case {case:?}: {member} must be an RFC 3339 date-time string, got {value:?}")
    });
    let parsed = DateTime::from_str(text, Format::DateTime).unwrap_or_else(|error| {
        panic!("case {case:?}: {member} must parse as a date-time ({error}), got {text:?}")
    });
    assert!(
        text.contains('T'),
        "case {case:?}: {member} must be an ISO-8601 date-time, got {text:?}"
    );
    assert!(
        text.ends_with('Z'),
        "case {case:?}: {member} must be a UTC date-time closed by Z, got {text:?}"
    );
    let renderings: Vec<String> = [FractionalSeconds::Milliseconds, FractionalSeconds::Canonical]
        .into_iter()
        .filter_map(|width| date_time_text_with(&parsed, width))
        .collect();
    assert!(
        !renderings.is_empty(),
        "case {case:?}: {member} must name a renderable instant, got {text:?}"
    );
    assert!(
        renderings.iter().any(|rendering| rendering == text),
        "case {case:?}: {member} must be one of this service's date-time renderings of the \
         instant it names, expected one of {renderings:?}, got {text:?}"
    );
    parsed
}

/// How many fractional-second digits one reported date-time carries — `0` for text with no
/// fractional group at all.
///
/// Here rather than in one suite because both the width suites read it: the width a member
/// carries is asserted by several rules (the service's own instants, and a published
/// reporting period's).
pub fn fraction_digits(text: &str) -> usize {
    text.rsplit_once('.')
        .map_or(0, |(_, tail)| tail.trim_end_matches('Z').len())
}

/// The endpoint host every request of this harness is addressed to — and therefore the
/// host an announced document URL names, since a document URL names the endpoint the
/// caller reached the emulator on.
pub const ENDPOINT: &str = "artifact.eu-west-1.amazonaws.com";

/// A SigV4 credential scope naming this service. It is what routes a request to the
/// artifact service; its region is the one the CALLER presented, which is not what an ARN
/// this service mints names (see [`HOME_REGION`]).
pub const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/artifact/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The region [`SIGNED_FOR_EU_WEST_1`] signs for.
pub const REGION: &str = "eu-west-1";

/// A credential scope whose region field does not have an AWS region's shape. It still
/// names the `artifact` signing name, so the request routes and the handler runs.
pub const SIGNED_FOR_A_MALFORMED_REGION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/not_a_region/artifact/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The Region every ARN this service mints names, whatever Region a request was signed
/// for: this service's endpoints are partitional, so a call reaches it in the partition's
/// one Region and the resources it reports are homed there
/// (`crate::state::SERVICE_REGION`).
pub const HOME_REGION: &str = "us-east-1";

/// A credential scope for `region`, in the shape SigV4 declares.
pub fn signed_for(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/artifact/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

/// `AcceptanceType$EXPLICIT`, whose member doc in this service's Smithy model
/// (`smithy_query` shape=AcceptanceType) is "Require explicit click-through acceptance of
/// the Term associated with this Report."
pub const ACCEPTANCE_EXPLICIT: &str = "EXPLICIT";

/// `AcceptanceType$PASSTHROUGH`, whose member doc in the same model is "Do not require
/// explicit click-through acceptance of the Term associated with this Report".
pub const ACCEPTANCE_PASSTHROUGH: &str = "PASSTHROUGH";

/// One row of the service-owned catalog this emulator publishes.
pub struct Expected {
    pub id: &'static str,
    pub name: &'static str,
    pub series: &'static str,
    pub category: &'static str,
    /// One of `AcceptanceType`'s values (`EXPLICIT` | `PASSTHROUGH`).
    pub acceptance_type: &'static str,
    /// How many fractional-second digits this report's PUBLISHED reporting-period
    /// boundaries are reported with — `3` for a row published at millisecond resolution
    /// and `0` for one published at second resolution. Catalog content of the row, which is
    /// why it is spelled per row here: the published catalog carries both, two rows whose
    /// boundaries fall on the same instant included.
    ///
    /// [`Expected::period_width_is_recorded`] says whether the corpus disclosed this row's
    /// width or the catalog inferred it.
    pub period_fraction_digits: usize,
    /// Whether a recording discloses the width above for this row. `false` marks a row whose
    /// published period text the corpus never showed, so the width beside it is the
    /// catalog's inference and this table only pins that the WIRE agrees with the stored
    /// record — not that the record is right.
    pub period_width_is_recorded: bool,
    /// Every published version of this report, ascending.
    pub versions: &'static [i64],
}

impl Expected {
    /// The newest version this report publishes — the one `ListReports` projects.
    pub fn latest(&self) -> i64 {
        self.versions
            .iter()
            .copied()
            .next_back()
            .expect("every catalog row publishes a version")
    }

    /// Whether downloading this report requires the explicit click-through acceptance of
    /// the term governing it — what its `AcceptanceType` says
    /// ([`ACCEPTANCE_EXPLICIT`] / [`ACCEPTANCE_PASSTHROUGH`]).
    pub fn requires_explicit_acceptance(&self) -> bool {
        self.acceptance_type == ACCEPTANCE_EXPLICIT
    }
}

/// A catalog row a suite drives the download gate through.
///
/// Every published report's download needs the receipt of an acceptance:
/// `GetReportRequest$termToken` is `@required`
/// (`smithy_query(query="operation",operation="GetReport")`), so the gate is not a property
/// of a row's `AcceptanceType` — which tells a client whether a click-through is asked of
/// the person downloading, and is catalog content of the report it is reported for — and any
/// published row exercises it.
pub fn a_gated_report() -> &'static Expected {
    CATALOG
        .first()
        .expect("the catalog publishes a report")
}

/// The catalog the emulator serves, in the ascending report-id order `ListReports` uses.
///
/// AWS Artifact has no `CreateReport`: the catalog is service-owned, so these rows are
/// the published report set. They are spelled out here, independently of the seed in
/// `src/state.rs`, so a changed or fabricated catalog fails these suites rather than
/// quietly redefining what they assert. Every row is a report whose PUBLISHED IDENTITY a
/// recording of a live `ListReports` discloses — the id AWS publishes it under and the
/// title, series and category published for that id — because a row keyed by anything else
/// is an entry the service does not publish (see `programme_reports` and
/// `accessibility_reports` in `src/state.rs`).
///
/// A published title is spelled as it is published, punctuation included: the recorded
/// entry of the accessibility-conformance class is titled
/// "Accessibility Conformance Report (VPAT) - <product>", which `ShortStringAttribute`'s
/// `@pattern` (a bound on what a REQUEST may send) does not admit.
///
/// The rows differ along everything the rules generalise over: report series, category and
/// how many versions a report has (one, two, three and seven), and the width its published
/// reporting period is stated at (none and three digits). The catalog holds both of
/// the classes AWS publishes: one row per compliance programme, and one row per product
/// evaluated for accessibility conformance (the `ACR` series).
pub const CATALOG: &[Expected] = &[
    Expected {
        id: "report-073F0fUCdVVNKJrF",
        name: "AWS Outposts Rack Information Security FAQ",
        series: "AWS Services",
        category: "Alignment Documents",
        acceptance_type: "PASSTHROUGH",
        period_fraction_digits: 0,
        period_width_is_recorded: false,
        versions: &[1, 2, 3],
    },
    Expected {
        id: "report-0QjvdIs6Bsw4uPxb",
        name: "Accessibility Conformance Report (VPAT) - Amazon Connect",
        series: "ACR",
        category: "Certifications and Attestations",
        acceptance_type: "PASSTHROUGH",
        period_fraction_digits: 3,
        period_width_is_recorded: false,
        versions: &[1, 2],
    },
    Expected {
        id: "report-0c1IXmudeXuTlHJJ",
        name: "Accessibility Conformance Report (VPAT) - Amazon Polly",
        series: "ACR",
        category: "Certifications and Attestations",
        acceptance_type: "PASSTHROUGH",
        period_fraction_digits: 0,
        period_width_is_recorded: true,
        versions: &[1, 2, 3],
    },
    Expected {
        id: "report-5eevElBv6MyRmQsD",
        name: "United Arab Emirates (UAE) Information Assurance Regulation (IAR) \
               Compliance Assessment Report",
        series: "UAE TDRA IAR",
        category: "Certifications and Attestations",
        acceptance_type: "PASSTHROUGH",
        period_fraction_digits: 0,
        period_width_is_recorded: true,
        versions: &[1, 2, 3, 4, 5, 6, 7],
    },
    Expected {
        id: "report-7g5j2DTVeNXWx7St",
        name: "Accessibility Conformance Report (VPAT) - AWS Transfer Family",
        series: "ACR",
        category: "Certifications and Attestations",
        acceptance_type: "PASSTHROUGH",
        period_fraction_digits: 3,
        period_width_is_recorded: true,
        versions: &[1],
    },
];

/// One emulator over `engine`, so a suite can reach the same store the handler reads —
/// the secret its pagination cursors are sealed under, for instance.
pub fn emulator_on(engine: Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// One emulator: a router carrying only this service, over one shared engine.
pub fn emulator() -> MultiServiceRouter {
    emulator_on(Arc::new(engine::InMemoryEngine::new()))
}

/// What the emulator answered: the HTTP status, the `x-amzn-errortype` header a restJson1
/// client resolves an error shape from, and the JSON body.
pub struct Answer {
    pub status: u16,
    /// The `x-amzn-errortype` header, or the empty string when the answer carries none —
    /// which is every success. Carried here so a suite asserting the SHAPE a refusal
    /// travels in does not need a sender of its own.
    pub error_type: String,
    pub body: Value,
}

impl Answer {
    /// The wire error code (`__type`), or the empty string on a success.
    pub fn error_code(&self) -> &str {
        self.body["__type"].as_str().unwrap_or_default()
    }

    /// The `reports` list a paginated report operation returns.
    pub fn reports(&self) -> &[Value] {
        self.body["reports"].as_array().map_or(&[], |items| items)
    }

    /// The `nextToken` the answer carries, if any.
    pub fn next_token(&self) -> Option<String> {
        self.body["nextToken"].as_str().map(str::to_string)
    }
}

pub async fn get(router: &MultiServiceRouter, uri: &str) -> Answer {
    get_signed(router, uri, SIGNED_FOR_EU_WEST_1).await
}

/// One request under ANY method, with the body that method carries: the sender a suite
/// needs for a write, a removal or a read alike, so no suite grows a second copy of the
/// request builder. `get` above is this one specialised to a read.
pub async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Bytes) -> Answer {
    send_signed(router, method, uri, body, Some(SIGNED_FOR_EU_WEST_1)).await
}

/// The ONE request builder of this harness: `method` and `uri`, the body that method
/// carries, and the credential scope to present — `None` for a request that presents none
/// at all, which is a request a client can make and which the service still has to answer
/// from its own state.
pub async fn send_signed(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Bytes,
    authorization: Option<&str>,
) -> Answer {
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", ENDPOINT);
    if !body.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    if let Some(scope) = authorization {
        builder = builder.header("authorization", scope);
    }
    let request = builder
        .body(body)
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = error_type_of(&response);
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer {
        status,
        error_type,
        body,
    }
}

/// The `x-amzn-errortype` header of one answer, or the empty string when it carries none.
fn error_type_of(response: &::http::Response<Bytes>) -> String {
    response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string()
}

pub async fn get_signed(router: &MultiServiceRouter, uri: &str, authorization: &str) -> Answer {
    send_signed(router, "GET", uri, Bytes::new(), Some(authorization)).await
}

/// `InquiryStatus`'s non-terminal value — the status `CreateComplianceInquiry` answers its
/// 202 with, and the one the clock takes an inquiry off once its processing is due to be
/// over.
pub const INQUIRY_PROCESSING: &str = "PROCESSING";

/// How long a suite waits for the transition the CLOCK owes an inquiry before giving up.
///
/// Generous on purpose: it bounds the wait on a CONDITION, not the span itself
/// (`crate::state::INQUIRY_PROCESSING_SPAN`), so a loaded or slow host cannot turn the wait
/// into a failure.
pub const SETTLE_DEADLINE: ::std::time::Duration = ::std::time::Duration::from_secs(30);

/// How long one turn of the settle poll rests before looking again.
///
/// `std::thread::sleep` rather than `tokio::time::sleep`: the workspace pins tokio without
/// its `time` feature.
const SETTLE_POLL_INTERVAL: ::std::time::Duration = ::std::time::Duration::from_millis(20);

/// `GetComplianceInquiryMetadata` for one inquiry.
pub async fn get_compliance_inquiry_metadata(
    router: &MultiServiceRouter,
    inquiry_id: &str,
) -> Answer {
    get(
        router,
        &format!("/v1/compliance-inquiry/getMetadata?complianceInquiryId={inquiry_id}"),
    )
    .await
}

/// Wait until `inquiry_id`'s processing is OVER — until a metadata read reports any
/// `InquiryStatus` but [`INQUIRY_PROCESSING`] — and answer the status it settled to.
///
/// The ONE place this crate's suites wait out the transition the clock owes an inquiry: the
/// handlers store the due instant rather than sleeping, so a suite that needs a settled
/// inquiry (an export, for instance, which is refused while one is still being processed)
/// polls for that CONDITION instead of resting for a fixed span. `case` names the row that
/// is waiting.
pub async fn settled_inquiry_status(
    router: &MultiServiceRouter,
    case: &str,
    inquiry_id: &str,
) -> String {
    let deadline = ::std::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let answer = get_compliance_inquiry_metadata(router, inquiry_id).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the metadata read must be served while waiting for the inquiry to \
             settle, got {} with {:?}",
            answer.status, answer.body
        );
        let status = answer.body["complianceInquiryDetail"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if status != INQUIRY_PROCESSING {
            return status;
        }
        assert!(
            ::std::time::Instant::now() < deadline,
            "case {case:?}: the inquiry must leave {INQUIRY_PROCESSING:?}, got {status:?}"
        );
        ::std::thread::sleep(SETTLE_POLL_INTERVAL);
    }
}

pub async fn list_reports(router: &MultiServiceRouter, query: &str) -> Answer {
    get(router, &format!("/v1/report/list{query}")).await
}

/// A case label for one page size, for a suite walking the catalog at several of them.
pub fn page_size_case(max_results: Option<i32>) -> String {
    match max_results {
        None => "maxResults absent".to_string(),
        Some(size) => format!("maxResults={size}"),
    }
}

/// Every entry of ONE whole walk of `ListReports` at `max_results`, in the order the pages
/// reported them, each paired with the 1-based page it came on.
///
/// The ONE catalog walker of this crate's suites: a suite asserting about the entries, the
/// pages they arrive on, or how a page size changes them builds on this rather than on a
/// copy of the paging loop. It asserts only what makes the walk a walk — every page is
/// served, a page holds at most `maxResults` entries, and the walk terminates — so each
/// suite's own rule is asserted over what it hands back.
pub async fn walk_reports(
    router: &MultiServiceRouter,
    case: &str,
    max_results: Option<i32>,
) -> Vec<(usize, Value)> {
    let mut entries: Vec<(usize, Value)> = Vec::new();
    let mut token: Option<String> = None;
    let mut page = 0usize;
    loop {
        page += 1;
        assert!(
            page <= CATALOG.len() + 1,
            "case {case:?}: a walk of {} reports must terminate, got {page} pages",
            CATALOG.len()
        );
        let mut query = String::new();
        if let Some(size) = max_results {
            query.push_str(&format!("?maxResults={size}"));
        }
        if let Some(value) = token.as_deref() {
            query.push(if query.is_empty() { '?' } else { '&' });
            query.push_str(&format!("nextToken={value}"));
        }
        let answer = list_reports(router, &query).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: page {page} of the enumeration must be served, got {} with {:?}",
            answer.status, answer.body
        );
        if let Some(size) = max_results {
            assert!(
                i32::try_from(answer.reports().len()).unwrap_or(i32::MAX) <= size,
                "case {case:?}: page {page} is cut at maxResults, got {} entries",
                answer.reports().len()
            );
        }
        for summary in answer.reports() {
            entries.push((page, summary.clone()));
        }
        match answer.next_token() {
            None => break,
            Some(issued) => token = Some(issued),
        }
    }
    entries
}

pub async fn list_report_versions(router: &MultiServiceRouter, query: &str) -> Answer {
    get(router, &format!("/v1/report/listVersions{query}")).await
}

pub async fn get_report_metadata(router: &MultiServiceRouter, query: &str) -> Answer {
    get(router, &format!("/v1/report/getMetadata{query}")).await
}

pub async fn get_term_for_report(router: &MultiServiceRouter, query: &str) -> Answer {
    get(router, &format!("/v1/report/getTermForReport{query}")).await
}

pub async fn get_report(router: &MultiServiceRouter, query: &str) -> Answer {
    get(router, &format!("/v1/report/get{query}")).await
}

/// What following an announced document URL served: the status, the content type and the
/// raw bytes — a document is not JSON, so it is kept as bytes rather than parsed.
pub struct Served {
    pub status: u16,
    pub content_type: String,
    pub bytes: Bytes,
}

/// Follow a `documentPresignedUrl` the service announced, exactly as a client does:
/// addressed to the endpoint that URL names ([`ENDPOINT`]) and with NO credential of any
/// kind, since the URL carries the token that authorises the fetch.
///
/// Asserts the announcement is absolute and names this service's own endpoint, so the URL a
/// suite follows is the one a client could follow; `case` names the row that announced it.
pub async fn follow_announced_url(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
) -> Served {
    let rest = url
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("case {case}: an announced URL is absolute, got {url:?}"));
    let (host, path_and_query) = rest
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case}: an announced URL carries a path, got {url:?}"));
    assert_eq!(
        host, ENDPOINT,
        "case {case}: an announced URL must name the endpoint the caller reached, got {url:?}"
    );

    let request = ::http::Request::builder()
        .method("GET")
        .uri(format!("/{path_and_query}"))
        .header("host", ENDPOINT)
        .body(Bytes::new())
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    Served {
        status,
        content_type,
        bytes: response.into_body(),
    }
}
