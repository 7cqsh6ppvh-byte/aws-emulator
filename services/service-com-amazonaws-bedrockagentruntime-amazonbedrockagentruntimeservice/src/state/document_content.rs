// SPDX-License-Identifier: CC0-1.0

//! What `GetDocumentContent` may hand a caller: the CONTENT of one ingested document of a
//! knowledge base, and where a caller can fetch it.
//!
//! A knowledge base, its data sources and the documents their ingestions took in all
//! belong to the Bedrock Agent build-time plane, and the bytes of a document taken from an
//! S3 data source belong to the object store. This plane writes neither, so everything
//! here is a READ of those two stores, in that lock order:
//!
//! * a knowledge base, a data source or a document that plane does not hold is the
//!   modelled `ResourceNotFoundException`, never an invented document;
//! * the content a caller is pointed at is the content the ingestion really took in, so
//!   the `mimeType` and the length reported are that content's own and the URL leads to
//!   those very bytes in this emulator — a client that follows it reads what was ingested.
//!
//! WHERE those bytes live is not a property of the request, and the model draws no
//! distinction between the ways a document reaches a knowledge base: a content read
//! answers the same 200 for every document the plane holds. So each way of holding the
//! bytes has an address of its own ([`ContentLocation`]):
//!
//! * a document taken from an OBJECT is addressed at that object in the store that holds
//!   it, so a fetch reads the same bytes a re-ingestion would;
//! * a document whose bytes travelled INLINE in the ingestion request lives in the
//!   build-time plane's own record of it, so it is addressed on this service's own content
//!   plane (`crate::service`), which serves those stored bytes back.
//!
//! WHICH RENDERING of the document is addressed is the request's ([`Rendering`]): the
//! document as it was ingested, or the text extracted from it as JSON
//! ([`extracted_document`]). The extracted rendering is no object of the store the document
//! came from — it exists because the parse produced it — so it is always served by this
//! service's own content plane, computed from the document's bytes the way this emulator's
//! ingestion reads them.
//!
//! An address is PRE-SIGNED, and it also carries an authenticator this service's store
//! minted for exactly that document ([`ContentAddress::cursor`],
//! [`ComAmazonawsBedrockagentruntimeAmazonbedrockagentruntimeserviceState::content_token`]):
//! a pre-signed fetch carries no caller identity of its own, so the authenticator is what
//! stands in for the authorization decision the read made before it minted the address. An
//! address a caller assembled, or one minted for another document, reaches nothing.

use std::time::SystemTime;

use ::service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::state as agent_state;
use ::service_com_amazonaws_s3_amazons3::state as s3_state;

use super::ComAmazonawsBedrockagentruntimeAmazonbedrockagentruntimeserviceState;

/// Why a document's content cannot be served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentRefusal {
    /// A store this read needs is not on this engine, so nothing can be said about the
    /// document — answered with a modelled server error, never with a not-found.
    StoreUnavailable,
    /// The Bedrock Agent plane holds no knowledge base of that identifier.
    UnknownKnowledgeBase,
    /// That knowledge base holds no data source of that identifier.
    UnknownDataSource,
    /// That data source holds no document of that identifier.
    UnknownDocument,
    /// The document names a source object the object store no longer holds, so its content
    /// cannot be described or fetched. The string is the URI the ingestion recorded.
    SourceObjectGone(String),
    /// The ingestion that took the document in carried no content for it at all: its
    /// content names neither an object nor any of the inline members the kind it declares
    /// carries bytes in, so there is nothing to describe or fetch.
    ContentNotIngested,
}

/// Where the content of one ingested document lives, and so what address a caller fetches
/// it from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentLocation {
    /// The object the ingestion read the document from, addressed in the object store.
    Object {
        /// The bucket the source object lives in.
        bucket: String,
        /// The key of the source object within that bucket.
        key: String,
    },
    /// Bytes the ingestion request itself carried, held on the build-time plane's record of
    /// the document and served by this service's own content plane.
    Ingested,
}

/// The content of one ingested document: what it is, how long it is, and where it lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentContent {
    /// The content's own media type, as the store that holds the bytes reports it.
    pub mime_type: String,
    /// How many bytes the content carries.
    pub length: i64,
    /// Where those bytes live, which is what the address a caller is handed leads to.
    pub location: ContentLocation,
}

/// The `DocumentOutputFormat` a request that names none takes: the document as it was
/// ingested (`smithy_query(query="shape",shape="DocumentOutputFormat")` -> RAW,
/// EXTRACTED).
pub const OUTPUT_FORMAT_RAW: &str = "RAW";

/// The `DocumentOutputFormat` naming the text extracted from the document rather than the
/// document itself. See [`OUTPUT_FORMAT_RAW`].
pub const OUTPUT_FORMAT_EXTRACTED: &str = "EXTRACTED";

/// The media type the EXTRACTED rendering of a document is served under: "For EXTRACTED
/// format, this is always application/json"
/// (`smithy_query(query="shape",shape="GetDocumentContentResponse")`).
pub const EXTRACTED_MEDIA_TYPE: &str = "application/json";

/// WHICH rendering of a document a read asks for, and so what the address it hands out
/// leads to.
///
/// Both are renderings of the SAME ingested document, so neither can make a document exist
/// nor hide that it does not: the knowledge base, the data source and the document resolve
/// first, and the rendering decides only what the address serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rendering {
    /// The document as it was ingested: its own bytes under its own media type, which is
    /// what a read naming no `outputFormat` asks for ([`OUTPUT_FORMAT_RAW`]).
    Raw,
    /// The text extracted from the document, as JSON ([`OUTPUT_FORMAT_EXTRACTED`]).
    Extracted,
}

impl Rendering {
    /// The rendering the modelled `DocumentOutputFormat` value `output_format` names, or
    /// `None` for a value that enum does not declare.
    #[must_use]
    pub fn of_output_format(output_format: &str) -> Option<Self> {
        match output_format {
            OUTPUT_FORMAT_RAW => Some(Self::Raw),
            OUTPUT_FORMAT_EXTRACTED => Some(Self::Extracted),
            _ => None,
        }
    }

    /// The `DocumentOutputFormat` value that names this rendering, which is how an address
    /// of this content plane carries it.
    #[must_use]
    pub fn output_format(self) -> &'static str {
        match self {
            Self::Raw => OUTPUT_FORMAT_RAW,
            Self::Extracted => OUTPUT_FORMAT_EXTRACTED,
        }
    }
}

/// The `InlineContentType` whose bytes are TEXT, the other being carried as bytes with a
/// media type of their own
/// (`smithy_query(query="shape",shape="InlineContentType",model_path="services/service-com-amazonaws-bedrockagent-amazonbedrockagentbuildtimelambda/smithy-model/com-amazonaws-bedrockagent-amazonbedrockagentbuildtimelambda.json")`
/// -> BYTE, TEXT).
const INLINE_CONTENT_TYPE_TEXT: &str = "TEXT";

/// The media type of inline TEXT content: the ingestion carried the document as text, and
/// `mimeType` reports "the original file type" of the content a read hands out.
const TEXT_CONTENT_MEDIA_TYPE: &str = "text/plain";

/// The content of the document `document_id` of `data_source_id` in `knowledge_base_id`.
///
/// `document_id` is the document's own identity within its data source: the id a custom
/// document was given, or the `s3://` URI an S3 document lives at
/// (`agent_state::DocumentKey`), so both forms of identity resolve here the way the plane
/// that owns them records them.
///
/// READ-ONLY for everything a later caller can observe. The one write on its path is the
/// Bedrock Agent plane materialising the status transitions its own clock had already made
/// due, which is owed whether or not anybody calls.
///
/// LOCK ORDER: the Bedrock Agent plane's store first and released before the object store
/// is reached, the order every cross-plane path of these services keeps.
pub fn document_content<Eng: Send + Sync + 'static>(
    engine: &Eng,
    knowledge_base_id: &str,
    data_source_id: &str,
    document_id: &str,
) -> Result<DocumentContent, ContentRefusal> {
    match ingested_bytes_of(engine, knowledge_base_id, data_source_id, document_id)? {
        // The bytes the ingestion carried: this service's own content plane serves them, so
        // the content is described from the record that holds them.
        Ingested::Inline { mime_type, bytes } => Ok(DocumentContent {
            mime_type,
            length: i64::try_from(bytes.len()).unwrap_or(i64::MAX),
            location: ContentLocation::Ingested,
        }),
        Ingested::Object(source_uri) => object_content(engine, &source_uri),
    }
}

/// The content of the object at `source_uri`, read in the service that OWNS it: its own
/// content type and byte count, and its address in that store.
fn object_content<Eng: Send + Sync + 'static>(
    engine: &Eng,
    source_uri: &str,
) -> Result<DocumentContent, ContentRefusal> {
    with_source_object(engine, source_uri, |bucket, key, object| DocumentContent {
        mime_type: object_media_type(object),
        length: i64::try_from(object.body.len()).unwrap_or(i64::MAX),
        location: ContentLocation::Object {
            bucket: bucket.to_string(),
            key: key.to_string(),
        },
    })
}

/// Read the object at `source_uri` in the service that OWNS it, answering what `read` makes
/// of it: the ONE place a document's source object is looked up, so what a content read
/// reports about it and what a fetch serves of it cannot disagree.
fn with_source_object<Eng: Send + Sync + 'static, T>(
    engine: &Eng,
    source_uri: &str,
    read: impl FnOnce(&str, &str, &s3_state::Object) -> T,
) -> Result<T, ContentRefusal> {
    let Some((bucket, key)) = split_object_uri(source_uri) else {
        return Err(ContentRefusal::SourceObjectGone(source_uri.to_string()));
    };
    let Some(objects) = s3_state::service_state(engine) else {
        return Err(ContentRefusal::StoreUnavailable);
    };
    let store = objects.lock();
    let object = store
        .bucket(bucket)
        .and_then(|held| held.object(key))
        .ok_or_else(|| ContentRefusal::SourceObjectGone(source_uri.to_string()))?;
    Ok(read(bucket, key, object))
}

/// The media type of one source object: the object store's own content type, which is what a
/// `GetObject` of the same object reports; S3 stores its documented default for a write that
/// named none.
fn object_media_type(object: &s3_state::Object) -> String {
    object
        .content_type
        .clone()
        .unwrap_or_else(|| s3_state::DEFAULT_CONTENT_TYPE.to_string())
}

/// The bytes of one ingested document, at most `limit` of them, with their media type and
/// the document's OWN byte count — read in the store that HOLDS them: the ingestion's own
/// record of the bytes that travelled with it, or the object the document was read from.
///
/// `limit` is a CLAMP that precedes the copy: a document may be as large as the object a
/// caller put in a bucket, so the leading `limit` bytes are what is copied out of the store
/// (and the copy taken under that store's guard is bounded by it), while the length answered
/// beside them is the content's own. The caller decides the ceiling
/// ([`EXTRACTED_TEXT_MAX_BYTES`]).
///
/// Every refusal of [`document_content`] is this read's too, and for the same reason: a
/// document the plane does not hold, and one whose source object the object store no longer
/// holds, have no bytes for any rendering of them to be computed from.
fn document_bytes<Eng: Send + Sync + 'static>(
    engine: &Eng,
    knowledge_base_id: &str,
    data_source_id: &str,
    document_id: &str,
    limit: usize,
) -> Result<(String, usize, Vec<u8>), ContentRefusal> {
    match ingested_bytes_of(engine, knowledge_base_id, data_source_id, document_id)? {
        Ingested::Inline { mime_type, bytes } => {
            let length = bytes.len();
            let mut leading = bytes;
            leading.truncate(limit);
            Ok((mime_type, length, leading))
        }
        Ingested::Object(source_uri) => with_source_object(engine, &source_uri, |_, _, object| {
            (
                object_media_type(object),
                object.body.len(),
                object.body.slice(0, limit).read_whole().unwrap_or_default(),
            )
        }),
    }
}

/// `text` cut to at most `limit` bytes, at a character boundary, so what is cut is always
/// text.
fn leading_text(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// How many bytes of a document's text one parsed rendering carries at most.
///
/// The emulator's OWN ceiling rather than a published one, and what bounds this read: the
/// rendering is computed per call from the bytes the ingestion took in, and a document may be
/// as large as the object a caller put in a bucket, so this bounds both the copy taken out of
/// the store ([`document_bytes`]) and the text the JSON is built from. It sits far above the
/// text a knowledge base's own ingestion retains per document
/// (`agent_state::ingestion_index::CHUNK_MAX_BYTES`, 16 KiB), so the parse of an ordinary
/// document is whole; a document longer than this is rendered with its LEADING text, which the
/// rendering says of itself beside the content's own byte count.
pub const EXTRACTED_TEXT_MAX_BYTES: usize = 256 * 1024;

/// The EXTRACTED rendering of one ingested document: "parsed text as JSON"
/// (`smithy_query(query="operation",operation="GetDocumentContent")`), as the bytes an
/// address of this content plane serves under [`EXTRACTED_MEDIA_TYPE`].
///
/// The TEXT is the one this emulator really reads out of the document: an ingestion of a
/// knowledge base reads a source document's bytes as text and runs no other extractor
/// (`agent_state::ingestion_index`), so the parsed rendering carries the text a retrieval of
/// the same document quotes its chunk from — never text no document holds. It is computed
/// from the stores that hold the document, so the rendering a read describes and the
/// rendering its address serves are the same bytes.
///
/// BOUNDED by [`EXTRACTED_TEXT_MAX_BYTES`]: the clamp precedes the copy taken out of the
/// store, and it is applied again to the decoded text, so neither the bytes this read copies
/// nor the JSON it builds grows with the size of what was once ingested.
///
/// The JSON names WHICH document was parsed, the content that was parsed (its media type, its
/// own byte count and the modality it was read in), the text the parse produced, and whether
/// that text is the whole of it.
pub fn extracted_document<Eng: Send + Sync + 'static>(
    engine: &Eng,
    target: &ContentAddress,
) -> Result<Vec<u8>, ContentRefusal> {
    let (mime_type, length, leading) = document_bytes(
        engine,
        &target.knowledge_base_id,
        &target.data_source_id,
        &target.document_id,
        EXTRACTED_TEXT_MAX_BYTES,
    )?;
    let decoded = String::from_utf8_lossy(&leading);
    let text = leading_text(&decoded, EXTRACTED_TEXT_MAX_BYTES);
    let parsed = ::serde_json::json!({
        "knowledgeBaseId": target.knowledge_base_id,
        "dataSourceId": target.data_source_id,
        "documentId": target.document_id,
        "mimeType": mime_type,
        "sourceFileModality": agent_state::ingestion_index::SOURCE_FILE_MODALITY_TEXT,
        "contentLength": length,
        "content": [{ "text": text }],
        "textTruncated": leading.len() < length || text.len() < decoded.len(),
    });
    // `Value`'s own rendering, which is total: every value above is a string, a number, a
    // boolean or a list of them, so there is no serialization that can fail here.
    Ok(parsed.to_string().into_bytes())
}

/// The bucket and the key an `s3://` URI addresses, or `None` for text that addresses no
/// object.
fn split_object_uri(uri: &str) -> Option<(&str, &str)> {
    uri.strip_prefix("s3://")?
        .split_once('/')
        .filter(|(bucket, key)| !bucket.is_empty() && !key.is_empty())
}

/// What the ingestion recorded as one document's content.
enum Ingested {
    /// The bytes travelled in the ingestion request, with the media type the kind the
    /// content declares gives them.
    Inline { mime_type: String, bytes: Vec<u8> },
    /// The document IS the object at this `s3://` URI.
    Object(String),
}

/// What the ingestion recorded as the content of that one document, read under the Bedrock
/// Agent plane's own guard.
fn ingested_bytes_of<Eng: Send + Sync + 'static>(
    engine: &Eng,
    knowledge_base_id: &str,
    data_source_id: &str,
    document_id: &str,
) -> Result<Ingested, ContentRefusal> {
    let Some(agents) = agent_state::service_state(engine) else {
        return Err(ContentRefusal::StoreUnavailable);
    };
    let mut store = agents.lock();
    store.materialise_due_transitions(SystemTime::now());
    if store.live_knowledge_base(knowledge_base_id).is_none() {
        return Err(ContentRefusal::UnknownKnowledgeBase);
    }
    if store
        .live_data_source_of(knowledge_base_id, data_source_id)
        .is_none()
    {
        return Err(ContentRefusal::UnknownDataSource);
    }
    // A document is identified within its data source by the kind of source it came from
    // and its own id in that source, so both kinds the plane records are looked for: the
    // id a custom document was pushed in under, and the URI an S3 document lives at.
    let document = [
        agent_state::DocumentKey::Custom(document_id.to_string()),
        agent_state::DocumentKey::S3(document_id.to_string()),
    ]
    .into_iter()
    .find_map(|key| store.document_of(knowledge_base_id, data_source_id, &key))
    .ok_or(ContentRefusal::UnknownDocument)?;

    // `CustomContent` and `InlineContent` are both discriminated — each documents its own
    // "choose a type and include the field that corresponds to it" — so the bytes are taken
    // from the member the kind the content names carries them in. Content that names an
    // object IS that object, for both the custom content that names one and the content of
    // an S3 data source.
    let content = &document.content;
    if let Some(inline) = content
        .custom
        .as_ref()
        .and_then(|custom| custom.inline_content.as_ref())
    {
        if inline.r#type == INLINE_CONTENT_TYPE_TEXT {
            return inline
                .text_content
                .as_ref()
                .map(|text| Ingested::Inline {
                    mime_type: TEXT_CONTENT_MEDIA_TYPE.to_string(),
                    bytes: text.data.clone().into_bytes(),
                })
                .ok_or(ContentRefusal::ContentNotIngested);
        }
        return inline
            .byte_content
            .as_ref()
            .map(|byte| Ingested::Inline {
                // The media type the ingestion declared for those bytes, which is the
                // document's "original file type" a content read reports.
                mime_type: byte.mime_type.clone(),
                bytes: byte.data.clone(),
            })
            .ok_or(ContentRefusal::ContentNotIngested);
    }
    content
        .s3
        .as_ref()
        .map(|s3| s3.s3_location.uri.clone())
        .or_else(|| {
            content
                .custom
                .as_ref()
                .and_then(|custom| custom.s3_location.as_ref())
                .map(|location| location.uri.clone())
        })
        .map(Ingested::Object)
        .ok_or(ContentRefusal::ContentNotIngested)
}

/// The `ResourceNotFoundException` message a content read answers for a knowledge base,
/// data source or document this emulator holds nothing for.
///
/// One sentence per resource KIND, built from the identifiers the request carried: the
/// variable part is the identifier of the resource that was not found, the rest is fixed
/// text for this error class, as AWS words it for this operation ("Knowledge Base with id
/// <id> does not exist"). The sibling resources are worded the same way, naming the kind
/// that was not found — a client reads the kind and the id out of the sentence to fix its
/// request.
pub fn not_found_message(
    refusal: &ContentRefusal,
    knowledge_base_id: &str,
    data_source_id: &str,
    document_id: &str,
) -> String {
    match refusal {
        ContentRefusal::UnknownDataSource => {
            format!("Data Source with id {data_source_id} does not exist")
        }
        ContentRefusal::UnknownDocument => {
            format!("Document with id {document_id} does not exist")
        }
        ContentRefusal::SourceObjectGone(uri) => format!(
            "Document with id {document_id} does not exist: its source {uri} is no longer \
             held by the object store"
        ),
        ContentRefusal::ContentNotIngested => format!(
            "Document with id {document_id} does not exist: the ingestion that took it in \
             carried no content for it"
        ),
        // Every other refusal is answered with another error entirely; the knowledge base
        // is the resource a request that got no further than its identifier names.
        _ => format!("Knowledge Base with id {knowledge_base_id} does not exist"),
    }
}

/// The `ResourceNotFoundException` message a content read answers for an IMAGE a request
/// names inside a document, worded the way the sibling resources of the same path are
/// ([`not_found_message`]): the kind that was not found and the identifier the request
/// carried for it.
///
/// An image is EMBEDDED in a document: it exists only because a parse of the document's
/// bytes pulled it out and recorded it beside the chunk it belongs to, which is also why a
/// request names one by the `_media_id` a retrieval reported in that chunk's metadata.
/// Nothing in this emulator parses a document: the fields an ingestion records about a
/// document are the ones `agent_state::ingestion_index` names, none of them a media record
/// ([`ingested_bytes_of`] reads every form of content one can carry, and each is the
/// document's own bytes), and every chunk a retrieval of this plane reports is text, so no
/// result of it carries a media id for a request to name. No document therefore holds an
/// embedded image, and every identifier of one names an image that does not exist.
#[must_use]
pub fn media_not_found_message(media_id: &str) -> String {
    format!("Media with id {media_id} does not exist")
}

/// The `ValidationException` message a read that names an IMAGE beside a rendering of the
/// document is refused with, as AWS words it for this error class: fixed text apart from the
/// `outputFormat` the request carried.
///
/// `mediaId` asks for the address of one image "instead of the document", so the only
/// rendering such a read may ask for is the one the image was ingested in — the model
/// documents the pair that way ("you must omit `outputFormat` or set it to `RAW`",
/// `smithy_query(query="doc",shape="GetDocumentContentRequest",member="mediaId")`).
#[must_use]
pub fn format_excluded_by_media_message(output_format: &str) -> String {
    format!("OutputFormat {output_format} cannot be used when mediaId is supplied")
}

/// The first path segment every address of this service's own content plane carries, which
/// is what makes a request one that plane serves. No modelled route of any Bedrock model
/// publishes it, so an address here cannot collide with one.
const CONTENT_ROOT_SEGMENT: &str = "ingested-document-content";

/// The query field an address carries its AUTHENTICATOR in (see the module docs).
pub const DOCUMENT_TOKEN_FIELD: &str = "documentToken";

/// The query field an address carries the RENDERING it leads to in ([`Rendering`]), by the
/// `DocumentOutputFormat` value that names it. An address carrying none leads to the
/// rendering a read naming no `outputFormat` asks for.
///
/// It is part of the address, so it is inside the pre-signature the fetch is verified
/// against and inside the authenticator the store minted ([`ContentAddress::cursor`]): an
/// address handed out for one rendering of a document does not serve another.
pub const RENDERING_FIELD: &str = "outputFormat";

/// The byte that separates the fields of what an address's authenticator is computed over
/// ([`ContentAddress::cursor`]): a control character, which no identifier of the three can
/// spell (`DocumentId` is `@pattern ^\P{C}*$`).
const CURSOR_SEPARATOR: char = '\u{1f}';

/// Which document an address of this service's content plane names, and which rendering of
/// it that address leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentAddress {
    /// The knowledge base the document belongs to, by the bare id its plane keys it under.
    pub knowledge_base_id: String,
    /// The data source of that knowledge base the document belongs to.
    pub data_source_id: String,
    /// The document's own id within that data source.
    pub document_id: String,
    /// Which rendering of that document this address serves.
    pub rendering: Rendering,
}

impl ContentAddress {
    /// The address of the `rendering` of the document `document_id` of `data_source_id` in
    /// `knowledge_base_id`.
    #[must_use]
    pub fn new(
        knowledge_base_id: &str,
        data_source_id: &str,
        document_id: &str,
        rendering: Rendering,
    ) -> Self {
        Self {
            knowledge_base_id: knowledge_base_id.to_string(),
            data_source_id: data_source_id.to_string(),
            document_id: document_id.to_string(),
            rendering,
        }
    }

    /// The path this document's content is served at, DECODED, as the signer takes it.
    ///
    /// The document id is the address's TAIL because `DocumentId` admits any text but a
    /// control character — a `/` included — and SigV4 leaves a path's separators as
    /// written, so reading the id as everything after the fixed segments names the same
    /// document the URL was signed for whatever the id holds.
    #[must_use]
    pub fn path(&self) -> String {
        format!(
            "/{CONTENT_ROOT_SEGMENT}/{knowledge_base}/{data_source}/{document}",
            knowledge_base = self.knowledge_base_id,
            data_source = self.data_source_id,
            document = self.document_id,
        )
    }

    /// What an address's authenticator is computed over: every part of WHICH document this
    /// is and which rendering of it, in one text no two addresses share.
    fn cursor(&self) -> String {
        format!(
            "{rendering}{CURSOR_SEPARATOR}{knowledge_base}{CURSOR_SEPARATOR}{data_source}\
             {CURSOR_SEPARATOR}{document}",
            rendering = self.rendering.output_format(),
            knowledge_base = self.knowledge_base_id,
            data_source = self.data_source_id,
            document = self.document_id,
        )
    }
}

/// Whether `path` addresses this service's own content plane: its first segment is the one
/// every such address carries.
///
/// Read by `crate::service` to CLAIM such a request — the model binds no operation to this
/// path space, so the claim cannot be read off the routing table — while WHICH document an
/// address names, and whether this store minted it, are decided by
/// [`parse_content_address`] and [`ingested_content`].
#[must_use]
pub fn addresses_ingested_content(path: &str) -> bool {
    ::service_common::nth_path_segment(path, 0) == Some(CONTENT_ROOT_SEGMENT)
}

/// The document `segments` names, in the `rendering` the address asked for — a path's
/// segments, percent-decoded and with the empty ones KEPT — or `None` when they address no
/// document of this plane.
///
/// Built from the SAME parts [`ContentAddress::path`] lays out, so an address this service
/// minted resolves here and nothing else does, and an id is read back exactly as it was
/// written: the id is rejoined from every remaining segment, empty ones included, so two
/// ids differing only in their separators are two addresses rather than one.
#[must_use]
pub fn parse_content_address(
    segments: &[String],
    rendering: Rendering,
) -> Option<ContentAddress> {
    let (root, rest) = segments.split_first()?;
    if root != CONTENT_ROOT_SEGMENT {
        return None;
    }
    let (knowledge_base_id, rest) = rest.split_first()?;
    let (data_source_id, rest) = rest.split_first()?;
    let document_id = rest.join("/");
    if document_id.is_empty() {
        return None;
    }
    Some(ContentAddress {
        knowledge_base_id: knowledge_base_id.clone(),
        data_source_id: data_source_id.clone(),
        document_id,
        rendering,
    })
}

impl ComAmazonawsBedrockagentruntimeAmazonbedrockagentruntimeserviceState {
    /// The authenticator the address of `target` carries: this store's own tag over WHICH
    /// document the address names ([`ContentAddress::cursor`]), rendered as the hex the
    /// address spells it in.
    ///
    /// Computed under the secret this store drew from the system's randomness when it was
    /// created and never reveals (`service_common::page_tokens::PageTokenKey`, the one
    /// place this workspace authenticates a value a store hands out and takes back). So an
    /// address is a value only this store could have produced: a caller cannot assemble one
    /// for a document it was not handed an address for, and an address another process
    /// minted does not resolve here either.
    #[must_use]
    pub fn content_token(&self, target: &ContentAddress) -> String {
        ::hex::encode(self.document_address_key.mint(&target.cursor()))
    }
}

/// The content the address `target` names, as `(media type, bytes)`, or `None` when this
/// emulator serves no such content to this address.
///
/// `token` is the authenticator the address carries, which is checked against the one this
/// service's store minted for exactly this document BEFORE any document store is read: a
/// pre-signed fetch carries no caller identity of its own, so the authenticator is what
/// stands in for the authorization decision the read that minted the address made. An
/// address this store did not mint, one minted for another document or another rendering of
/// it, a document the plane no longer holds, and a document this plane serves no such
/// rendering of are all answered the same way, so a refusal tells a caller nothing about
/// which it was.
///
/// LOCK ORDER: this service's own store first, released before the build-time plane is
/// reached.
pub fn ingested_content<Eng: Send + Sync + 'static>(
    engine: &Eng,
    target: &ContentAddress,
    token: &str,
) -> Option<(String, Vec<u8>)> {
    let minted = {
        let state = super::service_state(engine)?;
        let store = state.lock();
        store
            .document_address_key
            .cursor_of(&::hex::decode(token).ok()?)?
    };
    if minted != target.cursor() {
        return None;
    }
    match target.rendering {
        Rendering::Raw => match ingested_bytes_of(
            engine,
            &target.knowledge_base_id,
            &target.data_source_id,
            &target.document_id,
        ) {
            Ok(Ingested::Inline { mime_type, bytes }) => Some((mime_type, bytes)),
            // A RAW address of this plane is minted only for content that travelled in the
            // ingestion; a document whose own bytes live in the object store is addressed
            // there.
            Ok(Ingested::Object(_)) | Err(_) => None,
        },
        // The parsed rendering of a document is no object of the store the document was read
        // from — it exists because the parse produced it — so this plane serves it for every
        // document the knowledge base holds, however the document's own bytes reached it.
        Rendering::Extracted => extracted_document(engine, target)
            .ok()
            .map(|parsed| (EXTRACTED_MEDIA_TYPE.to_string(), parsed)),
    }
}
