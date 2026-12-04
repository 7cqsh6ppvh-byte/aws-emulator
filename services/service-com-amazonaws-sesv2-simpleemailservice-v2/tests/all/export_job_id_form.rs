// SPDX-License-Identifier: CC0-1.0

//! The FORM of the `JobId` an operation addresses an export job by, end to end over HTTP.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with this
//! service registered — so routing, deserialization, the handler and serialization are
//! all exercised.
//!
//! The rule these cases pin: **a `JobId` outside the form this service mints an export
//! job's id in names no job the service could ever have minted**, so an operation that
//! addresses a job by its id answers its own input error — 400 `BadRequestException`,
//! `Invalid JobId` — rather than reporting a job that is not there. Only a value OF that
//! form reaches the lookup: one the account holds no job under is the modelled 404
//! `NotFoundException` naming the id, and the id a create minted is served.
//!
//! `JobId` carries no modelled pattern (`smithy_query(query="shape",shape="JobId")`
//! reports a `length: min 1` string); the form is the one this service hands the id back
//! in, a UUID's hyphenated 8-4-4-4-12 hexadecimal text
//! (`tests/all/minted_uuid_identifier_form.rs` pins that minting).
//!
//! The cases run over BOTH operations that address an export job by its id —
//! `GetExportJob` and `CancelExportJob` — and the table of malformed ids spans what the
//! rule generalises over: a value that is no identifier at all, too few and too many
//! groups, groups of the wrong width, non-hexadecimal characters inside a group of the
//! right width, and the hyphen-less and `urn:` spellings of a UUID that a `JobId` never
//! takes.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_sesv2_simpleemailservice_v2::state::{
    export_job_not_found, invalid_export_job_id,
};
use service_com_amazonaws_sesv2_simpleemailservice_v2::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region the cases execute in: the one their `Authorization` credential scope names.
const HOME: &str = "us-east-1";

/// `2026-01-01T00:00:00Z` and one day later, the interval the created export covers.
const DAY_START: i64 = 1_767_225_600;
const DAY_END: i64 = DAY_START + 86_400;

/// One answered request: the status, the error shape when there was one, and the parsed
/// body.
struct Reply {
    status: u16,
    error_type: Option<String>,
    body: Value,
}

impl Reply {
    /// The modelled error code the response names, or an empty string on success.
    fn error_code(&self) -> String {
        let raw = self
            .error_type
            .as_deref()
            .or_else(|| self.body.get("__type").and_then(Value::as_str))
            .unwrap_or_default();
        let name = raw.split('#').next_back().unwrap_or(raw);
        name.split(':').next().unwrap_or(name).to_string()
    }

    /// The message the error carried.
    fn message(&self) -> String {
        self.body
            .get("message")
            .or_else(|| self.body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The `JobId` a create answered with, or `""`.
    fn job_id(&self) -> String {
        self.body
            .get("JobId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// The emulated service behind its router.
struct Ses {
    router: MultiServiceRouter,
}

impl Ses {
    fn new() -> Self {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These cases exercise handler behaviour, not SigV4.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// Send one API request.
    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Reply {
        let payload = match &body {
            Some(value) => bytes::Bytes::from(serde_json::to_vec(value).expect("serialize body")),
            None => bytes::Bytes::new(),
        };
        let host = format!("email.{HOME}.amazonaws.com");
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{path}"))
            .header("host", host)
            .header("content-type", "application/json")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential=AKIAEMULATOR0000000/20260101/{HOME}/ses/aws4_request, \
                     SignedHeaders=host, Signature=00"
                ),
            )
            .body(payload)
            .expect("build request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_type = response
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
            error_type,
            body,
        }
    }

    /// Turn the account's Virtual Deliverability Manager configuration on, which is what
    /// an export job of either source type is created under
    /// (`tests/all/export_job_vdm_gate.rs`).
    async fn enable_vdm(&self) {
        let reply = self
            .call(
                "PUT",
                "/v2/email/account/vdm",
                Some(json!({"VdmAttributes": {"VdmEnabled": "ENABLED"}})),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "the account's VDM switch must be turned on, got {} {:?}",
            reply.status, reply.body
        );
    }

    /// `CreateExportJob` for a Message Insights export, which answers the minted `JobId`.
    async fn create_export_job(&self) -> Reply {
        self.call(
            "POST",
            "/v2/email/export-jobs",
            Some(json!({
                "ExportDataSource": {
                    "MessageInsightsDataSource": {"StartDate": DAY_START, "EndDate": DAY_END},
                },
                "ExportDestination": {"DataFormat": "JSON"},
            })),
        )
        .await
    }
}

/// The two operations that address an export job by its `JobId`: the method and the route
/// each one reaches the job at.
const BY_ID: &[(&str, &str, &str)] = &[
    ("GetExportJob", "GET", ""),
    ("CancelExportJob", "PUT", "/cancel"),
];

/// Values that are no `JobId` this service could have minted, each malformed in a
/// different way.
const MALFORMED: &[(&str, &str)] = &[
    ("no identifier at all", "not-a-valid-job-id"),
    ("a bare word", "job"),
    ("four groups", "f4d68b4e-6bcc-419f-b06d"),
    (
        "six groups",
        "f4d68b4e-6bcc-419f-b06d-595fce1cd801-595fce1cd801",
    ),
    ("a group one character short", "f4d68b4e-6bcc-419f-b06-595fce1cd801"),
    ("a group one character long", "f4d68b4e5-6bcc-419f-b06d-595fce1cd801"),
    (
        "a non-hexadecimal character inside a group of the right width",
        "f4d68b4z-6bcc-419f-b06d-595fce1cd801",
    ),
    (
        "the hyphen-less spelling of a UUID",
        "f4d68b4e6bcc419fb06d595fce1cd801",
    ),
    (
        "the urn spelling of a UUID",
        "urn:uuid:f4d68b4e-6bcc-419f-b06d-595fce1cd801",
    ),
];

/// A `JobId` of the minted form that this account holds no export job under.
const ABSENT_BUT_WELL_FORMED: &str = "f4d68b4e-6bcc-419f-b06d-595fce1cd801";

/// RULE: an id outside the minted form names no job, so each operation that addresses a
/// job by its id answers its own input error for it — while an id OF that form the
/// account holds no job under is the modelled absence, and the id a create minted is
/// served.
#[tokio::test]
async fn an_export_job_id_outside_the_minted_form_is_refused_as_invalid_input() {
    for (operation, method, suffix) in BY_ID {
        let ses = Ses::new();
        ses.enable_vdm().await;
        // A job the account really holds, so the cases are run against a store that has
        // one and the served leg below addresses it by the id its create answered with.
        let created = ses.create_export_job().await;
        assert_eq!(
            created.status, 200,
            "case {operation:?}: the export job must be created, got {} {:?}",
            created.status, created.body
        );
        let minted = created.job_id();
        assert!(
            !minted.is_empty(),
            "case {operation:?}: expected the minted JobId, got {:?}",
            created.body
        );

        for (malformed, job_id) in MALFORMED {
            let case = format!("{operation} / {malformed}");
            let reply = ses
                .call(
                    method,
                    &format!("/v2/email/export-jobs/{job_id}{suffix}"),
                    None,
                )
                .await;
            assert_eq!(
                (reply.status, reply.error_code().as_str()),
                (400, "BadRequestException"),
                "case {case:?}: expected the operation's input error, got {} {:?}",
                reply.status,
                reply.body
            );
            assert_eq!(
                reply.message(),
                invalid_export_job_id(),
                "case {case:?}: expected the sentence naming the member, got {:?}",
                reply.message()
            );
        }

        // An id of the minted form the account holds no job under is the modelled
        // absence, not the input error above.
        let case = format!("{operation} / a well-formed id of no job");
        let absent = ses
            .call(
                method,
                &format!("/v2/email/export-jobs/{ABSENT_BUT_WELL_FORMED}{suffix}"),
                None,
            )
            .await;
        assert_eq!(
            (absent.status, absent.error_code().as_str()),
            (404, "NotFoundException"),
            "case {case:?}: expected the modelled absence, got {} {:?}",
            absent.status,
            absent.body
        );
        assert_eq!(
            absent.message(),
            export_job_not_found(ABSENT_BUT_WELL_FORMED),
            "case {case:?}: expected the sentence naming the id asked for, got {:?}",
            absent.message()
        );

        // And the id the create answered with is served by the same route.
        let case = format!("{operation} / the minted id");
        let served = ses
            .call(method, &format!("/v2/email/export-jobs/{minted}{suffix}"), None)
            .await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: expected the job to be served, got {} {:?}",
            served.status, served.body
        );
    }
}
