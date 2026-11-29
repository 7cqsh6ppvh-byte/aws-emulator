// SPDX-License-Identifier: CC0-1.0

//! Where one pushed document's CONTENT and its METADATA have to come from the
//! same kind of place.
//!
//! `IngestKnowledgeBaseDocuments` takes a document whose content travels IN the
//! request — `CustomContent` is "choose a `sourceType` and include the field
//! that corresponds to it", and `IN_LINE` is the value whose `inlineContent`
//! carries the document's own bytes — and a document's metadata is discriminated
//! the same way, `DocumentMetadata` being "choose a `type` and include the field
//! that corresponds to it" with `IN_LINE_ATTRIBUTE` carrying the attributes
//! themselves and `S3_LOCATION` naming a file to read them from
//! (`smithy_query(query="shape",shape="CustomContent,CustomSourceType,DocumentMetadata,MetadataSourceType")`).
//!
//! RECORDED, not modelled: the model expresses no rule ACROSS the two members,
//! and the service requires that a document whose content is defined inline
//! define its metadata inline too — a request carrying one whose metadata names
//! an external source instead is refused as malformed, with the fixed sentence
//! [`inline_metadata_required_message`] states and nothing written for any
//! document the request carried.

use super::*;
use crate::ops::types::KnowledgeBaseDocument;

/// The `CustomSourceType` value whose document's own bytes travel in the
/// request: the one that is "content defined inline to ingest into a knowledge
/// base". The other value the enum admits names a file to read the bytes from
/// (`smithy_query(query="shape",shape="CustomSourceType,CustomContent")` ->
/// IN_LINE, S3_LOCATION).
pub const INLINE_CONTENT_SOURCE_TYPE: &str = "IN_LINE";

/// The `MetadataSourceType` value whose attributes travel in the request, which
/// the modelled `DocumentMetadata$inlineAttributes` documents as the metadata a
/// caller "define[s] inline". The other value the enum admits names an S3 file
/// to read them from
/// (`smithy_query(query="shape",shape="MetadataSourceType,DocumentMetadata")` ->
/// IN_LINE_ATTRIBUTE, S3_LOCATION).
pub const INLINE_METADATA_SOURCE_TYPE: &str = "IN_LINE_ATTRIBUTE";

/// Whether `content` is defined INLINE: the document's own bytes travel in the
/// request rather than being read from somewhere the service has to fetch them.
///
/// The kind is read off the discriminator the model gives the content —
/// `CustomContent$sourceType` — and not off which sibling member happens to be
/// set, so a request that names one kind and carries another's member is judged
/// by the kind it named.
pub fn content_is_defined_inline(content: &DocumentContent) -> bool {
    content
        .custom
        .as_ref()
        .is_some_and(|custom| custom.source_type == INLINE_CONTENT_SOURCE_TYPE)
}

/// Whether `metadata` is defined INLINE: the attributes travel in the request
/// rather than in a file the service has to read.
pub fn metadata_is_defined_inline(metadata: &DocumentMetadata) -> bool {
    metadata.r#type == INLINE_METADATA_SOURCE_TYPE
}

/// The whole `ValidationException` message a document whose content is defined
/// inline while its metadata names an external source is refused with.
///
/// Entirely FIXED text for this error class: it names neither the document, nor
/// its position in the batch, nor a member, so nothing of the request fills it.
pub fn inline_metadata_required_message() -> String {
    "Because your document's content was defined inline, you must also define its metadata \
     inline. Retry your request with the metadata defined inline."
        .to_string()
}

/// The `ValidationException` message `document` is refused with when its content
/// and its metadata do not come from the same kind of place, or `None` when they
/// do — which a document carrying no metadata at all does, there being no second
/// source for the inline content to disagree with.
pub fn document_metadata_source_refusal(document: &KnowledgeBaseDocument) -> Option<String> {
    let metadata = document.metadata.as_ref()?;
    (content_is_defined_inline(&document.content) && !metadata_is_defined_inline(metadata))
        .then(inline_metadata_required_message)
}
