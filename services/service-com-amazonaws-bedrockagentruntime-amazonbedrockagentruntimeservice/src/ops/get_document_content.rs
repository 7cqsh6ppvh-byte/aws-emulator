// SPDX-License-Identifier: CC0-1.0

//! @op GetDocumentContent
//!
//! ## What this handler does
//!
//! `GetDocumentContent` answers WHERE to fetch the content of one document a knowledge
//! base's data source ingested, and what that content is:
//!
//! * the knowledge base, the data source and the document are the Bedrock Agent
//!   build-time plane's, so each one it does not hold is the modelled
//!   `ResourceNotFoundException` (HTTP 404) ([`crate::state::document_content`]);
//! * `presignedUrl` is a SigV4 query-signed URL for the document's content, signed by this
//!   emulator (`ctx.url_signer()`), so a client that follows it reads the very bytes the
//!   ingestion took in — the URL leads back here and never to the real service. HOW the
//!   document reached the knowledge base is not a property of the request and the model
//!   draws no distinction between the ways it can: a document taken from an object is
//!   addressed at that object, and one whose bytes travelled inline in the ingestion is
//!   addressed on this service's own content plane (`crate::service`), which serves those
//!   stored bytes;
//! * `mimeType` and `documentContentLength` are the content's own media type and byte
//!   count, as the store holding the bytes reports them, never guessed from the identifier.
//!
//! This operation is `@readonly`
//! (`smithy_query(query="operation",operation="GetDocumentContent")`) and writes nothing a
//! later caller can observe. Authorization is decided BEFORE any store is read, so an
//! unauthorized caller is refused the same way whether or not the document exists.
//!
//! ## Which rendering of the document it answers
//!
//! `outputFormat` selects the rendering of a document that EXISTS, and both values the
//! modelled `DocumentOutputFormat` declares are served:
//!
//! * `RAW` (the rendering a read naming no format asks for) — the document as it was
//!   ingested, under its own media type, at the address of its own bytes;
//! * `EXTRACTED` — "parsed text as JSON": the text this emulator's own ingestion reads out
//!   of the document's bytes ([`crate::state::document_content::extracted_document`]),
//!   reported under `application/json` as the model states for that format and addressed on
//!   this service's content plane, which computes exactly those bytes from the stores that
//!   hold the document. A value the enum does not declare never reaches the handler: the
//!   boundary validator refuses one against `DocumentOutputFormat`'s value set.
//!
//! The rendering is read only once the knowledge base, the data source and the document have
//! RESOLVED: it selects how a document that exists is rendered, so it can neither make a
//! document exist nor hide that it does not, and a read of a resource this emulator does not
//! hold is the modelled `ResourceNotFoundException` whatever rendering the request asked for.
//!
//! What the request has to satisfy on its own SHAPE is read the other way round, BEFORE any
//! resource of the path is resolved: such a fault is in the request whatever the stores
//! hold, so a client has to fix the request and the refusal stays the 400 that says so.
//!
//! `mediaId` names one IMAGE embedded in the document, and asks for that image's address
//! "instead of the document":
//!
//! * a request naming an image may ask for no other rendering of it than the one it was
//!   ingested in, so `mediaId` beside any `outputFormat` but `RAW` is the modelled
//!   `ValidationException` the service states for that pair, as the model documents it —
//!   the one rule of this operation that is about the request alone;
//! * an image embedded in a document exists only because a parse of that document pulled it
//!   out, and no document holds one here ([`crate::state::document_content`]), so a read
//!   naming one is the modelled `ResourceNotFoundException` for that media — never the
//!   whole document's address, which is what a read naming no media asks for.
//!
//! `userContext` IS served: it names the identity the read is narrowed to the authorized
//! documents of, and that narrowing withholds nothing here, because no document of a
//! knowledge base is ingested with an access control list and a document no ACL names is
//! withheld from nobody (the rule is stated once, in
//! [`crate::state::knowledge_base_retrieval`]).
//!
//! ## Shape of an operation
//!
//! Each operation is a struct that owns the shared engine and implements
//! [`smithy_server_runtime::Operation`]. The framework constructs one per service via
//! `GetDocumentContent::new(engine)` and drives it through the centralized request walk:
//! deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read and write it through the guard it hands back:
//!
//! ```ignore
//!     let state = crate::state::service_state(&*self.engine)
//!         .ok_or(/* a modelled server error */)?;
//!     state.lock().your_field = /* ... */;
//! ```
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! @generated by the emulator core scaffold op-stub generator.
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `GetDocumentContent`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice/smithy-model/com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice.json")
//! ```
//!
//! Retrieves the content of an ingested document from a knowledge base. Returns a
//! pre-signed URL for secure document access.
//!
//! ## Input
//!
//! * `dataSourceId` (DataSourceId, len ..10, pattern ^[0-9a-zA-Z]+$) **required** — The
//!   unique identifier of the data source that contains the document.
//! * `documentId` (DocumentId, len 1..1825, pattern ^\P{C}*$) **required** — The unique
//!   identifier of the document to retrieve content for.
//! * `mediaId` (MediaId, len 36..36, pattern ^[a-zA-Z0-9][a-zA-Z0-9-]{35}$) — The unique
//!   identifier (in UUID format) of an image embedded in the specified document. Set this
//!   parameter to the `_media_id` value in the metadata of the corresponding `Retrieve`
//!   result. If you specify this parameter, the response contains a pre-signed URL for the
//!   image instead of the document, and you must omit `outputFormat` or set it to `RAW`.
//! * `knowledgeBaseId` (KnowledgeBaseIdentifier, len 10..2048, pattern
//!   ^[0-9a-zA-Z]{10}$|^arn:aws(-[^:]+)?:bedrock:[a-z0-9-]{1,20}:[0-9]{12}:knowledge-base/[0-9a-zA-Z]{10}$)
//!   **required** — The unique identifier of the knowledge base that contains the document.
//! * `outputFormat` (DocumentOutputFormat, one of: EXTRACTED | RAW) — The output format for
//!   the document content. RAW returns the original file. EXTRACTED returns parsed text as
//!   JSON. Defaults to RAW.
//! * `userContext` (UserContext) — Contains information about the user making the request.
//!   This is used for access control filtering to ensure that results only include documents
//!   the user is authorized to access.
//!
//! ## Output
//!
//! * `documentContentLength` (Long) — The size of the document content in bytes available at
//!   the pre-signed URL.
//! * `mimeType` (String) **required** — The MIME type of the document content. For RAW
//!   format, this is the original file type (for example, application/pdf). For EXTRACTED
//!   format, this is always application/json.
//! * `presignedUrl` (PresignedUrl) **required** — A pre-signed URL for downloading the
//!   document content. The URL expires after 5 minutes.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — The request is denied because of missing access
//!   permissions. Check your permissions and retry your request.
//! * `InternalServerException` (HTTP 500) — An internal server error occurred. Retry your
//!   request.
//! * `ResourceNotFoundException` (HTTP 404) — The specified resource Amazon Resource Name
//!   (ARN) was not found. Check the Amazon Resource Name (ARN) and try your request again.
//! * `ThrottlingException` (HTTP 429) — The number of requests exceeds the limit. Resubmit
//!   your request later.
//! * `ValidationException` (HTTP 400) — Input validation failed. Check your request
//!   parameters and retry the request.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `GetDocumentContentError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `GetDocumentContentError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.bedrockagentruntime#GetDocumentContent")]
#[derive(Debug)]
pub enum GetDocumentContentErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::get_document_content::GetDocumentContentError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type GetDocumentContentError = crate::scaffolded::Scaffolded<GetDocumentContentErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<GetDocumentContentErrorModeled> for GetDocumentContentError {
    fn from(modeled: GetDocumentContentErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `GetDocumentContent` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct GetDocumentContent<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> GetDocumentContent<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for GetDocumentContent<Eng>
{
    type Input = GetDocumentContentInput;
    type Output = GetDocumentContentOutput;
    type Error = GetDocumentContentError;

    const NAME: &'static str = "GetDocumentContent";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::GET_DOCUMENT_CONTENT_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::GET_DOCUMENT_CONTENT_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        use crate::state::document_content as content;

        // The members that select WHAT of the document is addressed are read for their own
        // CONSISTENCY first: `mediaId` names one image embedded in the document and asks for
        // that image "instead of the document", so the only rendering it may ask of it is
        // the one the image was ingested in, as the model documents the pair. The fault is
        // in the request alone, so it is refused before any resource of the path is
        // resolved — a client has to fix the request whether or not the knowledge base, the
        // data source and the document exist, and the status class stays 400 rather than
        // becoming a report about a missing resource.
        if let (Some(_), Some(format)) =
            (input.media_id.as_deref(), input.output_format.as_deref())
        {
            if format != content::OUTPUT_FORMAT_RAW {
                return Err(refuse(content::format_excluded_by_media_message(format)));
            }
        }

        // Authorization is decided against the knowledge base the call reads — the resource
        // an identity-based policy for `bedrock:GetDocumentContent` names — and before any
        // store is read, so an unauthorized call is answered the same way whether or not
        // that document exists.
        let resource = crate::state::knowledge_base_retrieval::knowledge_base_resource_arn(
            ctx,
            &input.knowledge_base_id,
        );
        if let Err(denied) = crate::state::authorize(&*self.engine, ctx, Self::NAME, &resource) {
            return Err(GetDocumentContentErrorModeled::AccessDeniedException(denied).into());
        }

        // An identifier that names a knowledge base of another account, region or partition
        // names none this call can read, so it is answered not-found rather than reduced to
        // a bare id that would resolve in the caller's own place.
        let knowledge_base_id = crate::state::knowledge_base_retrieval::
            knowledge_base_id_from_identifier(
                &input.knowledge_base_id,
                &crate::state::request_region(ctx),
            );
        let found = match knowledge_base_id {
            Some(knowledge_base_id) => content::document_content(
                &*self.engine,
                knowledge_base_id,
                &input.data_source_id,
                &input.document_id,
            ),
            None => Err(content::ContentRefusal::UnknownKnowledgeBase),
        };
        let knowledge_base_id = knowledge_base_id.unwrap_or(&input.knowledge_base_id);
        let document = found.map_err(|refusal| {
            unservable_content(
                &refusal,
                knowledge_base_id,
                &input.data_source_id,
                &input.document_id,
            )
        })?;

        // Only NOW is the RENDERING of the document read: what this emulator can hand a
        // document in is not a property of the request, so it can neither make a document
        // exist nor hide that it does not, and a read of a resource this emulator does not
        // hold is the modelled `ResourceNotFoundException` whatever rendering the request
        // asked for.
        //
        // A value the model does not define never reaches here — the boundary validator
        // refuses one against `DocumentOutputFormat`'s value set before a handler runs — so
        // the arm below is the unreachable one of a total read, kept as a refusal rather than
        // a fallback so a gap in that validator could never turn into a read of a rendering
        // the request did not ask for.
        let rendering = match input.output_format.as_deref() {
            None => content::Rendering::Raw,
            Some(format) => content::Rendering::of_output_format(format).ok_or_else(|| {
                refuse(format!(
                    "outputFormat: {format:?} is not an output format of a document. \
                     Supported formats: {}, {}",
                    content::OUTPUT_FORMAT_EXTRACTED,
                    content::OUTPUT_FORMAT_RAW
                ))
            })?,
        };

        // An image EMBEDDED in the document is a resource of its own, and this emulator
        // holds none for any document (`crate::state::document_content`), so a read naming
        // one is answered for the media that was not found rather than with the address of
        // the whole document, which is what a read naming no media asks for.
        if let Some(media_id) = input.media_id.as_deref() {
            return Err(GetDocumentContentErrorModeled::ResourceNotFoundException(
                ResourceNotFoundException {
                    message: Some(content::media_not_found_message(media_id)),
                },
            )
            .into());
        }

        // The URL leads back to THIS emulator, signed by the framework's own signer, so the
        // client that follows it reads the rendering it was handed out for from the store
        // that holds it: the object the ingestion read, or — for the parsed text of a
        // document, and for bytes that travelled in the ingestion — this service's own
        // content plane, whose address also carries the authenticator this store minted for
        // exactly this document and this rendering.
        let served = match (rendering, &document.location) {
            (content::Rendering::Raw, content::ContentLocation::Object { bucket, key }) => {
                let path = format!("/{bucket}/{key}");
                Served {
                    mime_type: document.mime_type,
                    length: document.length,
                    presigned_url: self.sign(
                        ctx,
                        smithy_server_runtime::SignedUrlRequest::new(
                            ::http::Method::GET,
                            S3_SIGNING_NAME,
                            &path,
                        ),
                    )?,
                }
            }
            (content::Rendering::Raw, content::ContentLocation::Ingested) => {
                let address = content::ContentAddress::new(
                    knowledge_base_id,
                    &input.data_source_id,
                    &input.document_id,
                    rendering,
                );
                Served {
                    mime_type: document.mime_type,
                    length: document.length,
                    presigned_url: self.sign_on_content_plane(ctx, &address)?,
                }
            }
            // The parsed text of the document, which this emulator produces from the
            // document's own bytes rather than holding as an object of any store, so it is
            // reported and addressed as the content it is: its own media type, its own byte
            // count, and an address of this service's content plane that serves exactly
            // those bytes back.
            (content::Rendering::Extracted, _) => {
                let address = content::ContentAddress::new(
                    knowledge_base_id,
                    &input.data_source_id,
                    &input.document_id,
                    rendering,
                );
                let parsed = content::extracted_document(&*self.engine, &address).map_err(
                    |refusal| {
                        unservable_content(
                            &refusal,
                            knowledge_base_id,
                            &input.data_source_id,
                            &input.document_id,
                        )
                    },
                )?;
                Served {
                    mime_type: content::EXTRACTED_MEDIA_TYPE.to_string(),
                    length: i64::try_from(parsed.len()).unwrap_or(i64::MAX),
                    presigned_url: self.sign_on_content_plane(ctx, &address)?,
                }
            }
        };

        Ok(GetDocumentContentOutput {
            mime_type: served.mime_type,
            presigned_url: served.presigned_url,
            document_content_length: Some(served.length),
        })
    }
}

/// What a content read answers for the rendering it was asked for: the content's own media
/// type and byte count, and the address those very bytes are served at.
struct Served {
    mime_type: String,
    length: i64,
    presigned_url: String,
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> GetDocumentContent<Eng> {
    /// One pre-signed address, valid for [`PRESIGNED_URL_LIFETIME`].
    ///
    /// A read of a document this emulator holds owes an address the caller can fetch the
    /// content from, so a request that cannot be signed is a failure of the read rather
    /// than a success reporting an address nothing serves.
    fn sign(
        &self,
        ctx: &smithy_server_runtime::OperationContext<'_>,
        request: smithy_server_runtime::SignedUrlRequest<'_>,
    ) -> Result<String, GetDocumentContentError> {
        ctx.url_signer()
            .sign(request, PRESIGNED_URL_LIFETIME)
            .map(|signed| signed.as_str().to_string())
            .map_err(|error| {
                GetDocumentContentErrorModeled::InternalServerException(InternalServerException {
                    message: Some(format!(
                        "the document's content could not be addressed: {error}"
                    )),
                    reason: None,
                })
                .into()
            })
    }

    /// The authenticator this service's store mints for the address of `address`, which is
    /// what lets the content plane serve that one document to that one address.
    fn content_token(
        &self,
        address: &crate::state::document_content::ContentAddress,
    ) -> Result<String, GetDocumentContentError> {
        let state = crate::state::service_state(&*self.engine).ok_or_else(|| {
            GetDocumentContentErrorModeled::InternalServerException(InternalServerException {
                message: Some("the document content store is unavailable".to_string()),
                reason: None,
            })
        })?;
        let store = state.lock();
        Ok(store.content_token(address))
    }

    /// The pre-signed address of `address` on this service's OWN content plane: the path
    /// that names the document, the rendering the read asked for, and the authenticator this
    /// store minted for that pair, so the route serves exactly those bytes to exactly this
    /// address (`crate::service::ingested_content`).
    fn sign_on_content_plane(
        &self,
        ctx: &smithy_server_runtime::OperationContext<'_>,
        address: &crate::state::document_content::ContentAddress,
    ) -> Result<String, GetDocumentContentError> {
        let token = self.content_token(address)?;
        let path = address.path();
        self.sign(
            ctx,
            smithy_server_runtime::SignedUrlRequest::new(
                ::http::Method::GET,
                ctx.identity().signing_name(),
                &path,
            )
            .query(
                crate::state::document_content::RENDERING_FIELD,
                address.rendering.output_format(),
            )
            .query(crate::state::document_content::DOCUMENT_TOKEN_FIELD, &token),
        )
    }
}

/// How long the URL a content read hands out stays valid: "The URL expires after 5
/// minutes", as the modelled `presignedUrl` member documents.
const PRESIGNED_URL_LIFETIME: ::std::time::Duration = ::std::time::Duration::from_secs(5 * 60);

/// The signing name of the service that serves the object a document was ingested from, so
/// the signed URL verifies against the store that holds it.
const S3_SIGNING_NAME: &str = "s3";

/// This operation's modelled `ValidationException` (HTTP 400), naming the member that was
/// wrong and what it requires — the caller has to fix the request from this text alone.
fn refuse(message: String) -> GetDocumentContentError {
    GetDocumentContentErrorModeled::ValidationException(ValidationException {
        message: Some(message),
    })
    .into()
}

/// The modelled error a document whose content cannot be read earns, worded once for both
/// reads of one — the content a read DESCRIBES and the parsed rendering it computes — so the
/// two cannot answer the same missing resource differently.
///
/// A store this read needs that is not on this engine is a server error and never a client
/// fault; every other refusal is about a resource of the path this plane does not hold, which
/// is the modelled `ResourceNotFoundException` naming what could not be found
/// (`crate::state::document_content::not_found_message`).
fn unservable_content(
    refusal: &crate::state::document_content::ContentRefusal,
    knowledge_base_id: &str,
    data_source_id: &str,
    document_id: &str,
) -> GetDocumentContentError {
    use crate::state::document_content as content;

    if matches!(refusal, content::ContentRefusal::StoreUnavailable) {
        return GetDocumentContentErrorModeled::InternalServerException(InternalServerException {
            message: Some("the knowledge base store is unavailable".to_string()),
            reason: None,
        })
        .into();
    }
    GetDocumentContentErrorModeled::ResourceNotFoundException(ResourceNotFoundException {
        message: Some(content::not_found_message(
            refusal,
            knowledge_base_id,
            data_source_id,
            document_id,
        )),
    })
    .into()
}
