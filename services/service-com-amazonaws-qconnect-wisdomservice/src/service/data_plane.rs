// SPDX-License-Identifier: CC0-1.0

//! The data planes this service publishes URLs into, and the operation that serves them.
//!
//! Four paths bind no modelled operation — the content-upload slot a
//! `StartContentUpload` URL names, a content's stored asset, a message-template
//! attachment's file and an import job's own files — so the generated routing table
//! resolves none of them. They are
//! served HERE, by one author-written [`ErasedOperation`] the service names from
//! [`Service::override_operation`](smithy_server_runtime::Service::override_operation).
//!
//! That seam is what puts these planes BEHIND the emulator's own authentication: the
//! router resolves the operation first and authenticates the request against the schemes
//! that operation declares before running it, so a request to one of these paths is
//! verified exactly as a request to a modelled operation is. [`Self::auth_schemes`] names
//! the service's own SigV4 scheme, because the routing key of such a request names no
//! modelled operation to take the schemes from. The URLs the handlers hand out are
//! query-signed through `ctx.url_signer()`, so a caller that follows one presents that
//! signature, its expiry and the path it was signed for.
//!
//! The id in the path, the `urlExpiry` of the record it names and the headers the start
//! call published are kept as the further constraints they always were: the signature says
//! the URL came from this emulator and has not expired, and the record says what the
//! request may touch.

use super::*;

/// The data planes of this service, as one operation the router can authenticate and run.
///
/// Holds the SAME shared engine the generated entry threads into every operation, so the
/// plane reads and writes the one store the modelled operations do.
pub struct ContentDataPlane<Eng> {
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> ContentDataPlane<Eng> {
    /// Construct from the shared engine, like every operation in this crate.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }
}

/// Whether `path` is one of the data-plane paths, and so a request this operation serves
/// rather than one the routing table resolves.
pub fn serves(path: &str) -> bool {
    crate::state::parse_content_upload_path(path).is_some()
        || crate::state::parse_content_asset_path(path).is_some()
        || crate::state::parse_message_template_attachment_path(path).is_some()
        || crate::state::parse_import_job_asset_path(path).is_some()
}

impl<Eng: Send + Sync + 'static> ::smithy_server_runtime::ErasedOperation
    for ContentDataPlane<Eng>
{
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // A request to one of these paths names no modelled operation, so the router has
        // none to read the schemes from and falls back to these: this service's own, as
        // the model declares them for every operation of it. Naming them is what makes
        // the router verify the request's signature — the one in the query of the URL
        // this service handed out — before this operation runs.
        Some(&["aws.auth#sigv4"])
    }

    fn run<'r>(
        &'r self,
        _svc: &'r dyn ::smithy_server_runtime::Service,
        req: &'r RtRequest,
        _ctx: &'r ::smithy_server_runtime::OperationContext<'r>,
    ) -> ::smithy_server_runtime::BoxFuture<'r, RtResponse> {
        ::std::boxed::Box::pin(async move {
            // Each plane answers in its own small envelope rather than the service's
            // restJson1 one, because none of them is a modelled operation; see
            // [`upload_error`].
            let path = request_path(req.uri());
            if let Some(target) = crate::state::parse_content_upload_path(path) {
                return self.serve_content_upload(req, &target);
            }
            if let Some(target) = crate::state::parse_content_asset_path(path) {
                return self.serve_content_asset(req, &target);
            }
            if let Some(target) = crate::state::parse_import_job_asset_path(path) {
                return self.serve_import_job_asset(req, &target);
            }
            match crate::state::parse_message_template_attachment_path(path) {
                Some(target) => self.serve_message_template_attachment(req, &target),
                // Unreachable: the service names this operation only for a path
                // [`Self::serves`] admits.
                None => upload_error(404, "NoSuchUpload", UPLOAD_NOT_FOUND_MESSAGE),
            }
        })
    }
}

/// This service's model-derived half with the AUTHENTICATION layer's refusal of a
/// DATA-PLANE request stated in that plane's own envelope (see [`upload_error`]).
///
/// A request following one of the URLs this service hands out is a presigned object request:
/// its credential travels in the URL's query, and every client of such a URL — the SDKs, the
/// CLI, any S3-style uploader — reads a refusal of it as an XML `<Error>` document. The
/// emulator verifies every signature centrally and a service never checks one itself, so the
/// verdict about that credential is reached by the authentication layer and reported with a
/// code of its own; the one seam handed that code is the service's own definition, where
/// `refusal_response` renders it. A refusal rendered in this service's restJson1 envelope is
/// a body such a client cannot parse at all, whatever its code says.
///
/// Nothing else is restated: identity, the routing table, the protocol, every other
/// rendering and every refusal of a MODELLED operation come from the wrapped definition
/// untouched. Nothing here reads a credential, a secret or any state — the request is read
/// only for the PATH it addresses.
pub struct DataPlaneRefusal<D> {
    inner: D,
}

impl<D: ::smithy_server_runtime::ErasedServiceDefinition> DataPlaneRefusal<D> {
    /// Wrap a service's definition.
    pub fn new(inner: D) -> Self {
        Self { inner }
    }
}

impl<D: ::smithy_server_runtime::ErasedServiceDefinition>
    ::smithy_server_runtime::ErasedServiceDefinition for DataPlaneRefusal<D>
{
    fn identity(&self) -> &::smithy_server_runtime::ServiceIdentity {
        self.inner.identity()
    }

    fn protocol(&self) -> &dyn ::smithy_server_runtime::ServerHttpProtocol {
        self.inner.protocol()
    }

    fn routing_table(&self) -> &::smithy_server_runtime::OperationRoutingTable {
        self.inner.routing_table()
    }

    fn routing_error_response(&self, req: &RtRequest) -> RtResponse {
        self.inner.routing_error_response(req)
    }

    fn framework_error_response(
        &self,
        error: ::aws_smithy_schema_server::ProtocolError,
        req: &RtRequest,
    ) -> RtResponse {
        self.inner.framework_error_response(error, req)
    }

    fn refusal_response(
        &self,
        error: ::aws_smithy_schema_server::ProtocolError,
        chosen: Option<Refused>,
        req: &RtRequest,
    ) -> RtResponse {
        if let ::aws_smithy_schema_server::ProtocolError::Unauthenticated { code, .. } = &error {
            if serves(request_path(req.uri())) {
                let (code, message) = plane_credential_refusal(code, req);
                return upload_error(PLANE_CREDENTIAL_REFUSAL_STATUS, code, message);
            }
        }
        self.inner.refusal_response(error, chosen, req)
    }

    fn wire_protocol(&self, req: &RtRequest) -> ::smithy_server_runtime::WireProtocol<'_> {
        self.inner.wire_protocol(req)
    }
}

/// The status a presigned request the emulator's authentication layer refused is answered
/// with: the object store these planes stand in for refuses every unusable credential at
/// one status, and says WHICH way it was unusable in the document's `<Code>`.
const PLANE_CREDENTIAL_REFUSAL_STATUS: u16 = 403;

/// How a plane states the credential verdict the authentication layer `reported` about `req`.
///
/// The layer names the one class a caller can act on — a signature that does not verify
/// under the credential it presented — and that is the class the object store words with its
/// own signature sentence ([`SIGNATURE_MISMATCH_CODE`]). It reaches ONE verdict for the rest:
/// a URL presented after its own window has passed, one presenting a credential that resolves
/// to nothing, and one presenting none at all. The object store words the first of those as
/// the expired request it is — the same sentence this plane answers a write past the UPLOAD's
/// own `urlExpiry` with — and every other as an access denial, each with fixed text and
/// nothing of the request; which it is is read back off the URL's own window
/// ([`super::signature_window::presigned_window_passed`]).
fn plane_credential_refusal(reported: &str, req: &RtRequest) -> (&'static str, &'static str) {
    if reported == SIGNATURE_MISMATCH_CODE {
        return (SIGNATURE_MISMATCH_CODE, SIGNATURE_MISMATCH_MESSAGE);
    }
    if super::signature_window::presigned_window_passed(req, ::std::time::SystemTime::now()) {
        return (PLANE_ACCESS_DENIED_CODE, UPLOAD_EXPIRED_MESSAGE);
    }
    (PLANE_ACCESS_DENIED_CODE, PLANE_ACCESS_DENIED_MESSAGE)
}

/// The code and the fixed sentence a plane answers a request whose credential is unusable
/// for any reason other than a signature that does not verify.
const PLANE_ACCESS_DENIED_CODE: &str = "AccessDenied";
const PLANE_ACCESS_DENIED_MESSAGE: &str = "Access Denied";

/// The planes themselves: one method per path [`ContentDataPlane::serves`] admits, each
/// reading and writing only the record the URL names.
impl<Eng: Send + Sync + 'static> ContentDataPlane<Eng> {
    /// Serve one request to a published upload URL.
    ///
    /// A `PUT` writes the asset into the upload the URL names — which is the only thing
    /// the plane can touch — and is refused when the URL is no longer usable, when the
    /// request does not carry the headers the start call published, or when the body is
    /// larger than this emulator stores. The upload, the knowledge base it was started
    /// under and the id in the path must all agree: a path that crosses one knowledge
    /// base with another's upload names nothing.
    pub(super) fn serve_content_upload(
        &self,
        req: &RtRequest,
        target: &crate::state::ContentUploadTarget,
    ) -> RtResponse {
        if req.method() != "PUT" {
            return upload_error(
                405,
                "MethodNotAllowed",
                "This upload URL is written by a single PUT",
            );
        }
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return upload_error(
                500,
                "InternalServerException",
                "the content-upload store is unavailable",
            );
        };
        let now = ::std::time::SystemTime::now();
        let mut store = state.lock();

        let resolved_knowledge_base = crate::state::resolve_id(&target.knowledge_base_label);
        let names_this_upload = store
            .content_upload(&target.upload_id)
            .is_some_and(|upload| resolved_knowledge_base == upload.knowledge_base_id);
        if !names_this_upload {
            return upload_error(404, "NoSuchUpload", UPLOAD_NOT_FOUND_MESSAGE);
        }
        // The URL stops being usable at its `urlExpiry`, so a late PUT is refused — and
        // the slot it named is reclaimed here, because the clock already owed it back.
        if store
            .content_upload(&target.upload_id)
            .is_some_and(|upload| upload.has_expired(now))
        {
            store.reclaim_expired_content_uploads(now);
            return upload_error(403, "AccessDenied", UPLOAD_EXPIRED_MESSAGE);
        }
        // `headersToInclude` is what the start call told the caller to send, and those
        // headers are signed into the URL, so a write that does not carry them does not
        // match the signature the URL presents: it is refused as that mismatch rather than
        // stored.
        let headers_satisfied = store
            .content_upload(&target.upload_id)
            .is_some_and(|upload| {
                upload.headers_satisfied(|name| {
                    req.headers()
                        .get(name)
                        .map(::std::string::ToString::to_string)
                })
            });
        if !headers_satisfied {
            return upload_error(403, SIGNATURE_MISMATCH_CODE, SIGNATURE_MISMATCH_MESSAGE);
        }
        let body = req.body().bytes().unwrap_or_default();
        if body.len() > crate::state::MAX_CONTENT_UPLOAD_BYTES {
            return upload_error(413, "EntityTooLarge", UPLOAD_TOO_LARGE_MESSAGE);
        }
        // The written bodies this store holds are bounded in AGGREGATE as well as one by
        // one (`crate::state::MAX_PENDING_UPLOAD_BYTES`), so a caller that opens many
        // uploads cannot hold the product of the two ceilings in this process's heap. A
        // write there is no room for stores nothing: the slot keeps the body it had.
        if !store.write_content_upload_body(&target.upload_id, body.to_vec()) {
            return upload_error(413, "EntityTooLarge", UPLOAD_STORE_FULL_MESSAGE);
        }
        let Some(upload) = store.content_upload_mut(&target.upload_id) else {
            // Unreachable: the lookups above found it while this lock is held.
            return upload_error(404, "NoSuchUpload", UPLOAD_NOT_FOUND_MESSAGE);
        };
        upload.received_at = Some(now);

        let mut resp = RtResponse::new(
            StatusCode::try_from(200u16).expect("200 is a valid status"),
            SdkBody::empty(),
        );
        resp.headers_mut().insert("content-length", "0");
        resp
    }

    /// Serve one request to a published attachment URL.
    ///
    /// A `GET` answers the file `CreateMessageTemplateAttachment` stored on the message
    /// template the URL names — which is the only thing the plane can touch, and it
    /// changes nothing — and is refused when the attachment's `urlExpiry` has passed. The
    /// attachment, the template that holds it and the knowledge base that holds the
    /// template must all agree: a path that crosses one template with another's attachment
    /// names nothing. A file only a published version still carries is served too, since
    /// `DeleteMessageTemplateAttachment` leaves every published version's attachments as
    /// they were.
    pub(super) fn serve_message_template_attachment(
        &self,
        req: &RtRequest,
        target: &crate::state::MessageTemplateAttachmentTarget,
    ) -> RtResponse {
        if req.method() != "GET" {
            return upload_error(
                405,
                "MethodNotAllowed",
                "This attachment URL is read by a single GET",
            );
        }
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return upload_error(
                500,
                "InternalServerException",
                "the message-template store is unavailable",
            );
        };
        let now = ::std::time::SystemTime::now();
        let store = state.lock();
        let knowledge_base_id = crate::state::resolve_id(&target.knowledge_base_label);
        let message_template_id = crate::state::resolve_id(&target.message_template_label);
        let Some(attachment) = store.stored_message_template_attachment(
            knowledge_base_id,
            message_template_id,
            &target.attachment_id,
        ) else {
            return upload_error(404, "NoSuchKey", ATTACHMENT_NOT_FOUND_MESSAGE);
        };
        // The URL stops being usable at the `urlExpiry` every read of the template
        // reports, so a late GET is refused rather than served: what the plane honours and
        // what a read publishes are the one stored instant.
        if attachment.has_expired_url(now) {
            return upload_error(403, "AccessDenied", UPLOAD_EXPIRED_MESSAGE);
        }
        let mut resp = RtResponse::new(
            StatusCode::try_from(200u16).expect("200 is a valid status"),
            SdkBody::from(attachment.body.clone()),
        );
        // The model carries no media type for an attachment file, so the plane claims
        // none: the bytes are served as the generic binary type, with the presentation the
        // upload gave. The presentation and the file NAME are both stored values that came
        // from a request, and a header's text is visible ASCII, so each is written only
        // when it is text a header may carry: a name of other scripts is served under the
        // presentation alone, and a presentation that is not header text under the fixed
        // [`ATTACHMENT_DISPOSITION`] — never as raw bytes in a header, and never through a
        // path that could unwind this request.
        resp.headers_mut()
            .insert("content-type", GENERIC_ASSET_CONTENT_TYPE);
        let presentation = attachment.content_disposition.to_ascii_lowercase();
        let presentation = if header_safe_text(&presentation) {
            presentation
        } else {
            ATTACHMENT_DISPOSITION.to_string()
        };
        let disposition = if header_safe_text(&attachment.name) {
            format!("{presentation}; filename=\"{}\"", attachment.name)
        } else {
            presentation
        };
        if resp
            .headers_mut()
            .try_insert("content-disposition", disposition)
            .is_err()
        {
            // Unreachable: every part of the value above is header text. The module's own
            // constant is served rather than unwinding this request.
            resp.headers_mut()
                .insert("content-disposition", ATTACHMENT_DISPOSITION);
        }
        resp.headers_mut()
            .insert("content-length", attachment.body.len().to_string());
        resp
    }

    /// Serve one request to a published content-asset URL.
    ///
    /// A `GET` answers the bytes `CreateContent` finalized into the content the URL names
    /// — which is the only thing the plane can touch, and it changes nothing — and is
    /// refused when the content's `urlExpiry` has passed. The content, the knowledge base
    /// it lives in and the id in the path must all agree: a path that crosses one
    /// knowledge base with another's content names nothing.
    pub(super) fn serve_content_asset(
        &self,
        req: &RtRequest,
        target: &crate::state::ContentAssetTarget,
    ) -> RtResponse {
        if req.method() != "GET" {
            return upload_error(
                405,
                "MethodNotAllowed",
                "This content URL is read by a single GET",
            );
        }
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return upload_error(
                500,
                "InternalServerException",
                "the content store is unavailable",
            );
        };
        let now = ::std::time::SystemTime::now();
        let store = state.lock();
        let knowledge_base_id = crate::state::resolve_id(&target.knowledge_base_label);
        let Some(content) = store.content(knowledge_base_id, &target.content_id) else {
            return upload_error(404, "NoSuchKey", ASSET_NOT_FOUND_MESSAGE);
        };
        // The URL stops being usable at the `urlExpiry` every read of the content
        // reports, so a late GET is refused rather than served: what the plane honours
        // and what a read publishes are the one stored instant.
        if content.has_expired_url(now) {
            return upload_error(403, "AccessDenied", UPLOAD_EXPIRED_MESSAGE);
        }
        let mut resp = RtResponse::new(
            StatusCode::try_from(200u16).expect("200 is a valid status"),
            SdkBody::from(content.body.clone()),
        );
        // The media type is a STORED value that came from a request, so it is written
        // with the fallible insert: a stored string no header may carry (a byte outside
        // visible ASCII, a line break) falls back to the generic binary type rather than
        // unwinding the request serving it. The length is this process's own number.
        if resp
            .headers_mut()
            .try_insert("content-type", content.content_type.clone())
            .is_err()
        {
            resp.headers_mut()
                .insert("content-type", GENERIC_ASSET_CONTENT_TYPE);
        }
        resp.headers_mut()
            .insert("content-length", content.body.len().to_string());
        resp
    }

    /// Serve one request to a published import-job URL.
    ///
    /// A `GET` answers one of the two files `StartImportJob` persisted on the job the URL
    /// names — the import file the job read, or the report of the records it could not
    /// import — which is the only thing the plane can touch, and it changes nothing. It is
    /// refused when the job's `urlExpiry` has passed. The job, the knowledge base it was
    /// started against and the id in the path must all agree: a path that crosses one
    /// knowledge base with another's job names nothing. A report path on a job every record
    /// of which was imported names no file either, which is what reporting no
    /// `failedRecordReport` means.
    pub(super) fn serve_import_job_asset(
        &self,
        req: &RtRequest,
        target: &crate::state::ImportJobAssetTarget,
    ) -> RtResponse {
        if req.method() != "GET" {
            return upload_error(
                405,
                "MethodNotAllowed",
                "This import job URL is read by a single GET",
            );
        }
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return upload_error(
                500,
                "InternalServerException",
                "the import-job store is unavailable",
            );
        };
        let now = ::std::time::SystemTime::now();
        let store = state.lock();
        let knowledge_base_id = crate::state::resolve_id(&target.knowledge_base_label);
        let Some(import_job) = store.import_job(knowledge_base_id, &target.import_job_id) else {
            return upload_error(404, "NoSuchKey", IMPORT_JOB_FILE_NOT_FOUND_MESSAGE);
        };
        // The URL stops being usable at the `urlExpiry` every read of the job reports, so a
        // late GET is refused rather than served: what the plane honours and what a read
        // publishes are the one stored instant.
        if import_job.has_expired_url(now) {
            return upload_error(403, "AccessDenied", UPLOAD_EXPIRED_MESSAGE);
        }
        let file = match target.asset {
            crate::state::ImportJobAsset::File => Some(&import_job.file),
            crate::state::ImportJobAsset::FailedRecordReport => import_job
                .failed_record_report
                .as_ref()
                .map(|report| &report.file),
        };
        let Some(file) = file else {
            return upload_error(404, "NoSuchKey", IMPORT_JOB_FILE_NOT_FOUND_MESSAGE);
        };
        let mut resp = RtResponse::new(
            StatusCode::try_from(200u16).expect("200 is a valid status"),
            SdkBody::from(file.clone()),
        );
        // The import file's media type is a STORED value that came from a request, so it is
        // written with the fallible insert, exactly as the content plane writes a content's
        // (a stored string no header may carry falls back to the generic binary type). The
        // report is a file this emulator wrote, in the one media type the import flow uses.
        let content_type = match target.asset {
            crate::state::ImportJobAsset::File => import_job.content_type.clone(),
            crate::state::ImportJobAsset::FailedRecordReport => {
                crate::state::CONTENT_TYPE_CSV.to_string()
            }
        };
        if resp
            .headers_mut()
            .try_insert("content-type", content_type)
            .is_err()
        {
            resp.headers_mut()
                .insert("content-type", GENERIC_ASSET_CONTENT_TYPE);
        }
        resp.headers_mut()
            .insert("content-length", file.len().to_string());
        resp
    }
}
