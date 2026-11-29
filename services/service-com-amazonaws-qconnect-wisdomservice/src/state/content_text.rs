// SPDX-License-Identifier: CC0-1.0

//! The TEXT one stored content is searched over: which of a content's fields are text,
//! which stored ASSETS are text at all, and how much text one query reads of it.
//!
//! More than one endpoint answers a caller's query out of the contents a knowledge base
//! holds — `QueryAssistant` ranks them as documents, `Retrieve` reports the matched text of
//! each — so this rule lives HERE rather than beside either of them: two copies of it would
//! let one endpoint find a document the other cannot, out of the same stored record.

use ::service_common::document_text_search::DocumentFields;

use super::Content;

/// Whether a content of this media type carries TEXT this emulator can search.
///
/// The modelled `ContentType` catalog
/// (`smithy_query(query="shape",shape="ContentType")`) admits text media types, two
/// JSON-source types, and the binary document types `application/pdf` and
/// `application/vnd.openxmlformats-officedocument.wordprocessingml.document`. The first
/// two kinds ARE text; extracting text from the binary two is not something this emulator
/// does, so their assets are not searched at all rather than searched as if their bytes
/// were prose.
pub fn carries_searchable_text(content_type: &str) -> bool {
    content_type.starts_with("text/") || content_type.starts_with("application/x.wisdom-json")
}

/// The stored asset of `content` as text, when it is text.
pub fn asset_text(content: &Content) -> Option<&str> {
    if !carries_searchable_text(&content.content_type) {
        return None;
    }
    ::std::str::from_utf8(&content.body).ok()
}

/// How many bytes of text one content is searched over: what a query reads of it, and so
/// what one term costs to compare against it.
///
/// It is the unit a searching endpoint charges its own work budget in, so the budget and
/// the scan cannot disagree about what a content costs.
pub fn searched_bytes(content: &Content) -> usize {
    content
        .name
        .len()
        .saturating_add(content.title.len())
        .saturating_add(asset_text(content).map_or(0, str::len))
}

/// The text fields of `content` a query is matched against: how the content is NAMED, its
/// TITLE, and its stored asset — the last only when that asset is text.
pub fn document_fields(content: &Content) -> DocumentFields<'_> {
    DocumentFields {
        name: &content.name,
        title: &content.title,
        body: asset_text(content),
    }
}
