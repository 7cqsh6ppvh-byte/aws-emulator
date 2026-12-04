// SPDX-License-Identifier: CC0-1.0

//! How this service words a member the REQUEST BOUNDARY refused for holding nothing.
//!
//! RULE: an identifier this service's requests name a catalog, a database, a table or a tag
//! with targets a string shape bounded below by one character (`CatalogIdString` and
//! `NameString` are `@length(min: 1, max: 255)`,
//! `smithy_query(query="shape",shape="CatalogIdString")`), and a member supplied with no
//! content is invalid input: Lake Formation answers it with the modelled
//! `InvalidInputException` — `errorKind` client, `httpError` 400,
//! `smithy_query(query="operation",operation="ListDataCellsFilter")` — and the sentence
//! [`crate::state::empty_member_refusal`] words, which names the member that failed.
//!
//! WHY the seam: the boundary validator holds each member to its `@length` before any
//! handler runs, so the EMPTY string is refused there rather than by the handler that would
//! otherwise word it. The framework's own wording for such a refusal names
//! `ValidationException`, a shape this model declares NOWHERE — and `restJson1` resolves the
//! error shape from `x-amzn-errortype`, so a client of this service is handed a class its
//! SDK cannot resolve and cannot branch on. This seam replaces that code and that sentence
//! with the modelled ones, so one rule answers a blank member whichever layer catches it:
//! the boundary for a member sent empty, [`crate::state::blank_member_refusal`] for one sent
//! as whitespace, which every modelled constraint admits.
//!
//! What stays the framework's: the status (400, which is already the httpError of the
//! modelled error) and the body the pre-dispatch envelope renders — a refusal raised before
//! a handler ran is rendered from that envelope rather than from a response this crate is
//! handed, as [`super::rest_json_error_body`] records.
//!
//! WHY one wording serves every operation: the seam is handed the violation, not the
//! operation it was raised for, so the code it names has to be one every operation of this
//! service can answer — and it is. Seventy-one of this model's seventy-two operations declare
//! `InvalidInputException` among their errors, and the one that does not,
//! `GetDataLakePrincipal`, takes a request with NO MEMBERS at all
//! (`smithy_query(query="shape",shape="GetDataLakePrincipalRequest")` reports an empty
//! member set), so no member-length violation can be raised for it and this seam can never
//! name the shape at an operation whose error set omits it.

use ::smithy_server_runtime::{Refusal, Refused, Violation, ViolationKind};

/// The modelled error this service answers invalid input with, as `x-amzn-errortype` names
/// the shape.
const INVALID_INPUT_EXCEPTION: &str = "InvalidInputException";

/// The segment the framework's member paths step from a collection into one of its elements
/// with (`columnNames.1.member`), which names no member of the request.
const COLLECTION_STEP: &str = "member";

/// The modelled refusal for a request the boundary turned away because a member of it holds
/// no content, or `None` for every other refusal — which keeps the framework's own wording.
pub fn blank_member(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    let blank = violations.iter().find(|violation| holds_no_content(violation))?;
    Some(Refused {
        code: INVALID_INPUT_EXCEPTION.to_string(),
        message: crate::state::empty_member_refusal(&member_name(&blank.path)),
    })
}

/// Whether `violation` is a member that had to hold SOMETHING and held nothing: the
/// `@length(min: 1)` class, and only where the value it rejected is blank.
///
/// A longer minimum is a different refusal — a value too SHORT rather than one that is not a
/// value at all — and keeps the framework's wording.
fn holds_no_content(violation: &Violation) -> bool {
    matches!(violation.kind, ViolationKind::MinLength(1))
        && violation
            .value
            .as_deref()
            .is_some_and(|rejected| rejected.trim().is_empty())
}

/// The member a framework path names, spelled as the MODEL spells it.
///
/// A path is dotted and lowerCamel (`table.catalogId`), with a collection contributing its
/// index and [`COLLECTION_STEP`], so the member is the last segment that names one and the
/// model's own spelling is that segment with its first character restored — the inverse of
/// the lowercasing the path applies, which touches the first character alone.
fn member_name(path: &str) -> String {
    let named = path
        .split('.')
        .rfind(|segment| {
            *segment != COLLECTION_STEP && !segment.chars().all(|c| c.is_ascii_digit())
        })
        .unwrap_or(path);
    let mut characters = named.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}
