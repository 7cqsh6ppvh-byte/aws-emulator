// SPDX-License-Identifier: CC0-1.0

//! The analysis-only block set of `AnalyzeDocument` over a page whose strokes carry a WIDE
//! anti-aliased EDGE, read off its own pixels.
//!
//! `Block$Relationships` is "a list of relationship objects that describe how blocks are
//! related to each other" — a `LINE` carries `CHILD` to the `WORD`s that make it up, a `KEY`
//! carries `VALUE` to its `VALUE` block — and `Block$BlockType` states `KEY_VALUE_SET` as
//! storing "the KEY and VALUE Block objects for linked text that's detected on a document
//! page". So which feature blocks exist, which kind each one is and which blocks each points
//! at all follow from the WORDS the page was read as. The rule under test, over a table of
//! pages rather than one recorded page: a page is read as the words it was SET with whatever
//! its strokes carry at their edges, so the blocks a `FORMS` analysis adds are one `KEY` and
//! one `VALUE` per labelled line, between them parenting exactly that line's `WORD` blocks,
//! one per word the page sets.
//!
//! The rows differ along what the rule generalises over: how much of an anti-aliased edge the
//! page's strokes carry (a crisply rendered page, one whose strokes were grown by a column
//! either side, and one softened so every stroke fades into the ground), the format the page
//! is submitted in, the type size it is set at, how many labelled lines it carries, and how
//! many words the label and the value are made of.
//!
//! What the edge does to a reading is why this is its own suite: the floor that tells ink from
//! ground either takes that edge off every stroke of the page — leaving every gap of a line
//! WIDER than the letterforms either side of it leave — or keeps it, leaving every gap
//! NARROWER by as much. A page of the second kind sets its spaces no wider than a crisp page
//! sets its side bearings, so a reading that measures its gaps against the letterforms alone
//! runs two of its words into one, reports one `WORD` block where the page set two, and
//! shifts every feature block that points at them.

use image::{GrayImage, ImageFormat, Luma};
use serde_json::{json, Value};

use crate::document_extraction::{
    block_id, block_type, blocks_of, call, child_ids, find, harness, of_type, related_ids,
};
use crate::raster_documents::raster_document;
use crate::typefaces::{dark_on_light, outline_page};

/// A page set with `lines` in the proportional outline face at `size` pixels, dark ink on a
/// light ground.
///
/// `pub(crate)`: `crate::zz_feature_probe` reads its pages off this same renderer rather than
/// growing one of its own.
pub(crate) fn page_set_with(lines: &[&str], size: f32) -> GrayImage {
    outline_page(lines, ttf_noto_sans::REGULAR, size, dark_on_light())
}

/// How far an edge is spread, in pixels: every pixel takes the darkest level within this many
/// columns and rows of itself, which is the ink a stroke carries past its own outline when the
/// floor telling ink from ground keeps its anti-aliased edge.
///
/// `pub(crate)` for the reason given on [`page_set_with`].
pub(crate) fn grown_ink(page: &GrayImage, reach: i64) -> GrayImage {
    if reach == 0 {
        return page.clone();
    }
    let (width, height) = (page.width() as i64, page.height() as i64);
    let mut out = page.clone();
    for y in 0..height {
        for x in 0..width {
            let mut darkest = u8::MAX;
            for dy in -reach..=reach {
                for dx in -reach..=reach {
                    let (at_x, at_y) = (x + dx, y + dy);
                    if at_x < 0 || at_y < 0 || at_x >= width || at_y >= height {
                        continue;
                    }
                    darkest = darkest.min(page.get_pixel(at_x as u32, at_y as u32).0[0]);
                }
            }
            out.put_pixel(x as u32, y as u32, Luma([darkest]));
        }
    }
    out
}

/// Soften `page`: every pixel takes the mean level of itself and its eight neighbours, so
/// every stroke fades into the ground over a column either side of itself.
fn softened(page: &GrayImage) -> GrayImage {
    let (width, height) = (page.width() as i64, page.height() as i64);
    let mut out = page.clone();
    for y in 0..height {
        for x in 0..width {
            let mut total = 0u32;
            let mut count = 0u32;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (at_x, at_y) = (x + dx, y + dy);
                    if at_x < 0 || at_y < 0 || at_x >= width || at_y >= height {
                        continue;
                    }
                    total += u32::from(page.get_pixel(at_x as u32, at_y as u32).0[0]);
                    count += 1;
                }
            }
            let level = u8::try_from(total / count.max(1)).unwrap_or(u8::MAX);
            out.put_pixel(x as u32, y as u32, Luma([level]));
        }
    }
    out
}

/// How the ink of one row's page carries its edges.
#[derive(Debug, Clone, Copy)]
enum Edge {
    /// Rendered as the rasteriser drew it.
    Crisp,
    /// Every stroke grown by `reach` columns and rows either side of itself.
    Grown(i64),
    /// Every stroke faded into the ground over a column either side of itself.
    Soft,
}

impl Edge {
    fn applied(self, page: &GrayImage) -> GrayImage {
        match self {
            Self::Crisp => page.clone(),
            Self::Grown(reach) => grown_ink(page, reach),
            Self::Soft => softened(page),
        }
    }
}

/// One page of the table: the lines it is set with, the size it is set at, what its strokes
/// carry at their edges, and the format it is submitted in.
struct Row {
    name: &'static str,
    lines: &'static [&'static str],
    size: f32,
    edge: Edge,
    format: ImageFormat,
}

/// The words a page set with `lines` holds, line by line: what it was SET with, which is what
/// the reading has to come back with one `WORD` block per.
fn words_set(lines: &[&str]) -> Vec<Vec<String>> {
    lines
        .iter()
        .map(|line| line.split_whitespace().map(ToString::to_string).collect())
        .collect()
}

/// The `EntityTypes` a block reports, in the order it reports them.
fn entity_types(block: &Value) -> Vec<String> {
    block
        .get("EntityTypes")
        .and_then(Value::as_array)
        .map(|types| {
            types
                .iter()
                .map(|entity| entity.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Read `row`'s page through `AnalyzeDocument` with the `FORMS` feature.
async fn analysed(row: &Row) -> (String, Vec<Value>) {
    let router = harness();
    let drawn = page_set_with(row.lines, row.size);
    let page = row.edge.applied(&drawn);
    let case = format!(
        "{:?} set at {} pixels with {:?} edges as {:?}",
        row.name, row.size, row.edge, row.format
    );
    let (status, body) = call(
        &router,
        "AnalyzeDocument",
        &json!({
            "Document": raster_document(&page, row.format),
            "FeatureTypes": ["FORMS"],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: a page in a format Textract reads must be read, got {status} with {body}"
    );
    (case, blocks_of(&body))
}

/// Assert the rule over `row`: the page is read as the words it was set with, and the `FORMS`
/// blocks are one `KEY` and one `VALUE` per labelled line, parenting exactly those words.
async fn assert_feature_blocks_follow_the_words(row: &Row) {
    let (case, blocks) = analysed(row).await;
    let set = words_set(row.lines);

    // The block list a page of labelled lines comes back as, in order: the PAGE, then each
    // line followed by the words it is made of, then the KEY and the VALUE of each field. A
    // reading that runs two words of a line into one reports one WORD block where the page set
    // two and shifts every block after it, so the ORDER is asserted as well as the counts.
    let kinds: Vec<String> = blocks
        .iter()
        .map(|block| block_type(block).to_string())
        .collect();
    let mut expected: Vec<String> = vec!["PAGE".to_string()];
    for line in &set {
        expected.push("LINE".to_string());
        expected.extend(line.iter().map(|_| "WORD".to_string()));
    }
    expected.extend(
        set.iter()
            .flat_map(|_| ["KEY_VALUE_SET".to_string(), "KEY_VALUE_SET".to_string()]),
    );
    assert_eq!(
        kinds, expected,
        "case {case}: the page sets {set:?}, so its blocks are the PAGE, each line with its \
         own words, and the KEY and VALUE of each field, in that order"
    );

    // One LINE per line of ink, and one WORD per word the page sets: the block list the
    // feature blocks point into.
    let lines = of_type(&blocks, "LINE");
    assert_eq!(
        lines.len(),
        set.len(),
        "case {case}: a page of {} lines of ink is read as that many LINE blocks, got {:?}",
        set.len(),
        of_type(&blocks, "LINE")
            .iter()
            .map(|line| line.get("Text").cloned().unwrap_or(Value::Null))
            .collect::<Vec<_>>()
    );
    let words = of_type(&blocks, "WORD");
    let set_count: usize = set.iter().map(Vec::len).sum();
    assert_eq!(
        words.len(),
        set_count,
        "case {case}: the page sets {set_count} words ({set:?}), so it must be read as that \
         many WORD blocks, got {:?}",
        words
            .iter()
            .map(|word| word.get("Text").cloned().unwrap_or(Value::Null))
            .collect::<Vec<_>>()
    );
    for word in &words {
        assert_eq!(
            word.get("TextType").and_then(Value::as_str),
            Some("PRINTED"),
            "case {case}: a word read off printed characters reports TextType PRINTED, got {word}"
        );
        assert_eq!(
            word.get("Geometry")
                .and_then(|geometry| geometry.get("RotationAngle"))
                .and_then(Value::as_f64),
            Some(0.0),
            "case {case}: a page set upright is read upright, so its WORD blocks report \
             RotationAngle 0, got {word}"
        );
    }

    // Every line of these pages labels a value, so FORMS reports one KEY and one VALUE for
    // each of them and nothing else.
    let sets = of_type(&blocks, "KEY_VALUE_SET");
    assert_eq!(
        sets.len(),
        set.len() * 2,
        "case {case}: {} labelled lines must answer with that many KEY and VALUE blocks, got \
         {} KEY_VALUE_SET blocks",
        set.len(),
        sets.len()
    );
    let keys: Vec<&&Value> = sets
        .iter()
        .filter(|block| entity_types(block) == vec!["KEY".to_string()])
        .collect();
    assert_eq!(
        keys.len(),
        set.len(),
        "case {case}: one half of each pair is the KEY, got {:?}",
        sets.iter().map(|block| entity_types(block)).collect::<Vec<_>>()
    );

    for (index, key) in keys.iter().enumerate() {
        // A KEY links its VALUE and parents the words that label the field; the VALUE
        // parents the words of the value. Between them they are exactly the line's own
        // words, in reading order: each half spans the words it was read from.
        let linked = related_ids(key, "VALUE");
        assert_eq!(
            linked.len(),
            1,
            "case {case}: KEY {index} links exactly one VALUE, got {linked:?}"
        );
        let value = find(&blocks, &linked[0]).unwrap_or_else(|| {
            panic!("case {case}: the VALUE {} a KEY links is not in the answer", linked[0])
        });
        assert_eq!(
            block_type(value),
            "KEY_VALUE_SET",
            "case {case}: the other half of a pair is a KEY_VALUE_SET, got {:?}",
            block_type(value)
        );
        assert_eq!(
            entity_types(value),
            vec!["VALUE".to_string()],
            "case {case}: the half a KEY links is the VALUE, got {:?}",
            entity_types(value)
        );

        let label: Vec<String> = child_ids(key);
        let carried: Vec<String> = child_ids(value);
        assert!(
            !label.is_empty() && !carried.is_empty(),
            "case {case}: KEY {index} and its VALUE each parent the words they were read \
             from, got {label:?} and {carried:?}"
        );
        let spanned: Vec<String> = label.iter().chain(carried.iter()).cloned().collect();
        for id in &spanned {
            let word = find(&blocks, id).unwrap_or_else(|| {
                panic!("case {case}: the word {id} a feature block parents is not in the answer")
            });
            assert_eq!(
                block_type(word),
                "WORD",
                "case {case}: a KEY_VALUE_SET parents WORD blocks, got {:?}",
                block_type(word)
            );
        }
        let line = lines.get(index).unwrap_or_else(|| {
            panic!("case {case}: the page must report a LINE for field {index}")
        });
        let own: Vec<String> = child_ids(line);
        assert_eq!(
            spanned, own,
            "case {case}: the KEY and the VALUE of field {index} together span exactly the \
             words of their line, in reading order"
        );
    }

    // Nothing points at a block that is not in the answer, whichever kind of edge the page
    // was read off.
    for block in &blocks {
        for kind in ["CHILD", "VALUE"] {
            for id in related_ids(block, kind) {
                assert!(
                    find(&blocks, &id).is_some(),
                    "case {case}: block {} points at {id} with a {kind} edge, which is not in \
                     the answer",
                    block_id(block)
                );
            }
        }
    }
}

/// The lines the rows are set with: one labelled line, whose label is two words and whose
/// value is one.
const ONE_FIELD: &[&str] = &["Account Number: 48213"];

/// Two labelled lines, the second carrying a value of two words: the count of feature blocks
/// follows the lines detected, and a half of several words parents all of them.
const TWO_FIELDS: &[&str] = &["Invoice Number: 7781", "Customer Name: Acme Corporation"];

#[tokio::test]
async fn forms_blocks_follow_the_words_of_a_page_whose_strokes_kept_their_edge() {
    // The ink's own edge is the axis: the same page rendered crisply, with every stroke grown
    // a column either side, and softened into the ground. A space of a page of the second and
    // third kinds measures no wider than a bearing of the first.
    for row in [
        Row {
            name: "one labelled line",
            lines: ONE_FIELD,
            size: 20.0,
            edge: Edge::Crisp,
            format: ImageFormat::Png,
        },
        Row {
            name: "one labelled line, every stroke grown a column",
            lines: ONE_FIELD,
            size: 20.0,
            edge: Edge::Grown(1),
            format: ImageFormat::Png,
        },
        Row {
            name: "one labelled line, softened into the ground",
            lines: ONE_FIELD,
            size: 20.0,
            edge: Edge::Soft,
            format: ImageFormat::Png,
        },
        Row {
            name: "one labelled line, grown and submitted as a JPEG",
            lines: ONE_FIELD,
            size: 20.0,
            edge: Edge::Grown(1),
            format: ImageFormat::Jpeg,
        },
    ] {
        assert_feature_blocks_follow_the_words(&row).await;
    }
}

#[tokio::test]
async fn forms_blocks_follow_the_words_of_a_page_set_small() {
    // The type size is the second axis: a page set a dozen pixels to the line carries an edge
    // as wide as the gaps its letterforms leave, so its spaces are the narrowest a reading has
    // to tell from a bearing. Two fields, so the count of feature blocks follows the lines.
    for row in [
        Row {
            name: "one labelled line set small",
            lines: ONE_FIELD,
            size: 10.0,
            edge: Edge::Crisp,
            format: ImageFormat::Png,
        },
        Row {
            name: "one labelled line set smaller still",
            lines: ONE_FIELD,
            size: 12.0,
            edge: Edge::Crisp,
            format: ImageFormat::Png,
        },
        Row {
            name: "two labelled fields, the second a value of two words",
            lines: TWO_FIELDS,
            size: 20.0,
            edge: Edge::Crisp,
            format: ImageFormat::Png,
        },
        Row {
            name: "two labelled fields, softened into the ground",
            lines: TWO_FIELDS,
            size: 20.0,
            edge: Edge::Soft,
            format: ImageFormat::Png,
        },
    ] {
        assert_feature_blocks_follow_the_words(&row).await;
    }
}
