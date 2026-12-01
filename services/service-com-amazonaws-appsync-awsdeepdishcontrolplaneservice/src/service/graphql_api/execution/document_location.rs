// SPDX-License-Identifier: CC0-1.0

//! WHERE in a request's own GraphQL document something a validation error is about was
//! written.
//!
//! A GraphQL error "may" carry "a list of locations, where each location is a map with the
//! keys `line` and `column`" and "both `line` and `column` are positive numbers starting from
//! `1`" (GraphQL's own response format), and a request-level error raised BEFORE execution is
//! about a position in the document rather than a path in the result — so an error this
//! endpoint reports for a selection or a variable definition states where that was written and
//! carries no `path` at all. AppSync names the SOURCE each position is counted in beside it,
//! which for a request's own document is nothing.
//!
//! The position is counted in the document's TEXT, from the byte offset the parser gives the
//! node, so it is the position in the document the client sent rather than in anything this
//! endpoint rewrote.

use super::*;

/// One position in a request's document: the line and the column a GraphQL error's own
/// `locations` entry states, both counted from one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocumentLocation {
    pub line: usize,
    pub column: usize,
}

impl DocumentLocation {
    /// Where `node` was written in `source`, or `None` when the node's own offset falls
    /// outside that text — which nothing the parser read out of `source` does.
    pub fn of(source: &str, node: &::apollo_parser::SyntaxNode) -> Option<Self> {
        Self::at(
            source,
            usize::try_from(u32::from(node.text_range().start())).unwrap_or(usize::MAX),
        )
    }

    /// Where the byte at `offset` falls in `source`: the line counted from one, and the
    /// column counted from one within that line, in CHARACTERS rather than bytes — a column
    /// is a position in the line as written, not a byte count into it.
    pub fn at(source: &str, offset: usize) -> Option<Self> {
        let read = source.get(..offset)?;
        Some(Self {
            line: read.matches('\n').count().saturating_add(1),
            column: read
                .rsplit_once('\n')
                .map_or(read, |(_, last)| last)
                .chars()
                .count()
                .saturating_add(1),
        })
    }

    /// This position as a GraphQL error's own `locations` member carries it: the one-element
    /// list of the position the error is about, with the SOURCE the position is counted in
    /// named beside it — nothing, because the position is counted in the request's own
    /// document and there is no other source to name.
    pub fn locations(&self) -> Json {
        json!([{
            "line": self.line,
            "column": self.column,
            SOURCE_NAME_MEMBER: Json::Null,
        }])
    }
}

/// The member one position names the source it is counted in: `null` for the request's own
/// document, which is the only source this endpoint counts a position in.
const SOURCE_NAME_MEMBER: &str = "sourceName";

/// The `locations` member a validation error carries for `location`, or nothing at all for an
/// error this endpoint could not place in the document.
///
/// The ONE place a validation error's position is written, so the selection stage and the
/// variable stage state a position the same way.
pub(super) fn located(location: Option<DocumentLocation>, error: &mut JsonMap<String, Json>) {
    if let Some(location) = location {
        error.insert(LOCATIONS_MEMBER.to_string(), location.locations());
    }
}

/// `error` with the position in the request's document it is about written onto it, or
/// `error` as it stands where there is no position to state.
///
/// A GraphQL error carries its `locations` whatever ELSE it carries: an error about a
/// selection that was executed names the path of the field in the result AND the position
/// that selection was written at, which is how tooling maps a reported error back onto the
/// document the client sent. The one place an error of a FIELD is given its position, so
/// every class of them — a bound the field met, a refusal of it, what its definition raised
/// and what it appended — states it the same way.
pub(super) fn located_error(error: Json, location: Option<DocumentLocation>) -> Json {
    let Json::Object(mut members) = error else {
        return error;
    };
    located(location, &mut members);
    Json::Object(members)
}

/// The member a GraphQL error states the positions it is about in.
const LOCATIONS_MEMBER: &str = "locations";

#[cfg(test)]
mod tests {
    use super::*;

    /// A position is counted from one along both axes, within the line the offset falls on.
    #[test]
    fn a_position_is_counted_from_one_along_both_axes() {
        /// One row: where in the text the offset falls, and the position it is.
        struct Row {
            case: &'static str,
            offset: usize,
            expected: Option<DocumentLocation>,
        }
        /// The position `line` and `column` name, as a row states one.
        fn at(line: usize, column: usize) -> Option<DocumentLocation> {
            Some(DocumentLocation { line, column })
        }
        // The rows differ along where in the text the offset falls: the origin, inside the
        // first line, the first byte of a later line, inside it, and past the end.
        let source = "query Q {\n  echo(id: $id)\n}";
        let rows: &[Row] = &[
            Row {
                case: "the document's own origin",
                offset: 0,
                expected: at(1, 1),
            },
            Row {
                case: "inside the first line",
                offset: 6,
                expected: at(1, 7),
            },
            Row {
                case: "the first byte of the second line",
                offset: 10,
                expected: at(2, 1),
            },
            Row {
                case: "inside the second line",
                offset: 12,
                expected: at(2, 3),
            },
            Row {
                case: "past the end of the document",
                offset: source.len() + 1,
                expected: None,
            },
        ];
        for row in rows {
            let actual = DocumentLocation::at(source, row.offset);
            assert_eq!(
                actual, row.expected,
                "case {:?}: expected {:?}, got {actual:?}",
                row.case, row.expected
            );
        }
    }
}
