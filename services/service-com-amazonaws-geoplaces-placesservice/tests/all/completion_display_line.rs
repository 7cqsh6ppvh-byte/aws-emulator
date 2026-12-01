// SPDX-License-Identifier: CC0-1.0

//! The one formatted line a completion is presented as, and the sections of THAT
//! line a completion marks as matched.
//!
//! `AutocompleteResultItem$Title` is "a formatted string for display when
//! presenting this result to an end user" — the single line an address box shows
//! for a completion, which is the assembled `Address$Label` ("the correctly
//! formatted address"), led by the place's own name where it has one. The
//! operations that report the place's NAME instead say so:
//! `GeocodeResultItem$Title` is "the localized display name of this result item"
//! and `SuggestResultItem$Title` "the display title that should be used when
//! presenting this option to the end user".
//!
//! `AutocompleteHighlights$Title` "indicates where the title field in the result
//! matches the input query", so its sections are `[StartIndex, EndIndex)` CHAR
//! spans of that whole line — including spans PAST the place's own name, which is
//! what a partially typed trailing term naming the locality, the street or the
//! postal code accounts for.
//!
//! The rows differ along WHICH component of the display line the typed words name
//! (the leading name alone, the name and the locality, the street, the postal code,
//! the region code) and how much of the last word was typed — which is what the
//! rule generalises over. The expected lines are the ones the seeded catalog
//! assembles (`seed_catalog` in `crate::state`), read back from the response's own
//! `Address.Label` by every row.

use serde_json::json;

use crate::places_catalog::{char_span, items, sections, text, Emulator};

/// Autocomplete's route (`POST /v2/autocomplete`, this crate's `OPERATIONS.md`).
const AUTOCOMPLETE: &str = "/v2/autocomplete";

/// The whole page (`AutocompleteRequest$MaxResults`, `range 1..20`), so a row's
/// completion is never cut off by the default page size.
const WHOLE_PAGE: i64 = 20;

/// One expected `Highlight`: `(StartIndex, EndIndex, Value)`.
type Expected = (i64, i64, &'static str);

/// A row of the display-line table.
struct LineRow {
    case: &'static str,
    /// `QueryText`, whose last term is partially typed.
    query: &'static str,
    /// The formatted display line the completion must report as its `Title`.
    line: &'static str,
    /// `Highlights.Title`, in the order the line spells the sections.
    sections: &'static [Expected],
    /// Does a section of this row fall PAST the place's own name — the segment the
    /// line leads with?
    past_the_name: bool,
}

#[tokio::test]
async fn a_completion_marks_the_sections_of_the_display_line_it_presents() {
    let emulator = Emulator::new();
    let rows = [
        LineRow {
            // Only the leading name is typed: the sections sit at the start of the
            // line, where the name is.
            case: "the-name-alone",
            query: "Space Need",
            line: "Space Needle, 400 Broad St, Seattle, WA 98109, United States",
            sections: &[(0, 10, "Space Need")],
            past_the_name: false,
        },
        LineRow {
            // The partially typed trailing term names the LOCALITY, which the line
            // spells after the name and the street: the section the client has to
            // emphasise lies past the name.
            case: "the-trailing-term-names-the-locality",
            query: "Space Needle Seattl",
            line: "Space Needle, 400 Broad St, Seattle, WA 98109, United States",
            sections: &[(0, 12, "Space Needle"), (28, 34, "Seattl")],
            past_the_name: true,
        },
        LineRow {
            // The trailing term names the STREET.
            case: "the-trailing-term-names-the-street",
            query: "Chihuly Harri",
            line: "Chihuly Garden and Glass, 305 Harrison St, Seattle, WA 98109, United States",
            sections: &[(0, 7, "Chihuly"), (30, 35, "Harri")],
            past_the_name: true,
        },
        LineRow {
            // The trailing term names the POSTAL CODE.
            case: "the-trailing-term-names-the-postal-code",
            query: "White House 205",
            line: "White House, 1600 Pennsylvania Ave NW, Washington, DC 20500, United States",
            sections: &[(0, 11, "White House"), (54, 57, "205")],
            past_the_name: true,
        },
        LineRow {
            // The trailing term names the REGION code, the shortest component the
            // line carries, and a word of the name ("Pike") recurs in the street
            // the line spells later: both occurrences are sections of their own.
            case: "the-trailing-term-names-the-region-code",
            query: "Pike Place Market WA",
            line: "Pike Place Market, 85 Pike St, Seattle, WA 98101, United States",
            sections: &[
                (0, 17, "Pike Place Market"),
                (22, 26, "Pike"),
                (40, 42, "WA"),
            ],
            past_the_name: true,
        },
        LineRow {
            // A place with no name of its own: its line IS its address, so every
            // section of it already lay past no name at all.
            case: "a-place-named-by-its-address",
            query: "400 Broad",
            line: "400 Broad St, Seattle, WA 98109, United States",
            sections: &[(0, 9, "400 Broad")],
            past_the_name: false,
        },
    ];

    for row in rows {
        let body = emulator
            .post_ok(
                row.case,
                AUTOCOMPLETE,
                &json!({"QueryText": row.query, "MaxResults": WHOLE_PAGE}),
            )
            .await;
        let found: Vec<String> = items(&body).iter().map(|item| text(item, "Title")).collect();
        let item = items(&body)
            .into_iter()
            .find(|item| text(item, "Title") == row.line)
            .unwrap_or_else(|| {
                panic!(
                    "case {}: expected the completion {:?} for the query {:?}, got {found:?}",
                    row.case, row.line, row.query
                )
            });

        // The `Title` is the formatted line, which is the assembled label the same
        // item reports: one text, so the sections below index both.
        let label = item
            .get("Address")
            .map(|address| text(address, "Label"))
            .unwrap_or_default();
        assert_eq!(
            text(&item, "Title"),
            label,
            "case {}: expected the Title to be the formatted display line of the place, \
             which is its Address.Label",
            row.case
        );

        let marked = sections(
            item.get("Highlights")
                .and_then(|highlights| highlights.get("Title")),
        );
        let expected: Vec<(i64, i64, String)> = row
            .sections
            .iter()
            .map(|(start, end, value)| (*start, *end, (*value).to_string()))
            .collect();
        assert_eq!(
            marked, expected,
            "case {}: Highlights.Title of {:?} for the query {:?}",
            row.case, row.line, row.query
        );

        // Every section indexes the line it belongs to, so a client can emphasise
        // exactly the characters it names.
        for (start, end, value) in &marked {
            assert_eq!(
                &char_span(row.line, *start, *end),
                value,
                "case {}: expected the section ({start}, {end}) to spell the span it marks \
                 in {:?}, got {value:?}",
                row.case,
                row.line
            );
        }

        // The leading segment of the line is the place's own name, where it has
        // one: a row that names a component after it reports a section beyond it.
        let name_end = row.line.find(", ").map_or(0, |at| {
            row.line[..at].chars().count() as i64
        });
        let beyond: Vec<&(i64, i64, String)> = marked
            .iter()
            .filter(|(start, _, _)| *start >= name_end)
            .collect();
        assert_eq!(
            !beyond.is_empty(),
            row.past_the_name,
            "case {}: expected sections past the leading name (ending at {name_end}) to be \
             {}, got {marked:?}",
            row.case,
            row.past_the_name
        );
    }
}

/// A query that names nothing the display line spells marks nothing: every
/// `HighlightList` member is optional, so "the query matched none of this text" is
/// an ABSENT member rather than an empty list.
#[tokio::test]
async fn a_completion_whose_line_the_query_does_not_spell_marks_nothing() {
    let emulator = Emulator::new();
    // The entry is held in Ukrainian and in English; asking for no language renders
    // it in its own, whose line spells none of the Latin text that was typed.
    let body = emulator
        .post_ok(
            "the-entry-s-own-language",
            AUTOCOMPLETE,
            &json!({"QueryText": "Simfero", "MaxResults": WHOLE_PAGE}),
        )
        .await;
    let item = items(&body)
        .into_iter()
        .find(|item| !text(item, "Title").is_ascii())
        .unwrap_or_else(|| {
            panic!(
                "case the-entry-s-own-language: expected a completion rendered in the entry's \
                 own language, got {:?}",
                items(&body)
            )
        });
    let title = text(&item, "Title");
    assert!(
        !title.to_lowercase().contains("simfero"),
        "case the-entry-s-own-language: expected the line not to spell what was typed, \
         got {title:?}"
    );
    let marked = sections(
        item.get("Highlights")
            .and_then(|highlights| highlights.get("Title")),
    );
    assert!(
        marked.is_empty(),
        "case the-entry-s-own-language: expected no Title section for {title:?}, got {marked:?}"
    );
}
