// SPDX-License-Identifier: CC0-1.0

//! One page, read down both synchronous paths: the words a page whose strokes kept their
//! ANTI-ALIASED EDGE is read as are the same words whichever operation read it.
//!
//! `DetectDocumentText` and `AnalyzeDocument` read one document the one way — the analysis path
//! ADDS the blocks the requested `FeatureTypes` name and changes none of the `PAGE`/`LINE`/`WORD`
//! blocks the detection path reports — so the `WORD` blocks a feature block points at through
//! `Relationships` are the very blocks a client would have got from the detection path. The rule
//! under test, over a table of pages rather than one recorded page: both paths report one `WORD`
//! per word the page SETS, with the same text and the same id, however much of an edge the
//! page's strokes carry at the floor telling ink from ground.
//!
//! The rows differ along what the rule generalises over: how much of an edge the strokes carry
//! (drawn as the rasteriser cut them, and grown a column either side) and the format the page is
//! submitted in.
//!
//! The file's name is an artefact of the tooling this suite was added with, which could create
//! and rewrite a file but neither rename nor delete one; what it holds is the two-path agreement
//! above.

use image::ImageFormat;
use serde_json::{json, Value};

use crate::document_extraction::{
    block_id, block_text, blocks_of, call, child_ids, harness, of_type,
};
use crate::feature_blocks_of_spread_ink::{grown_ink, page_set_with};
use crate::raster_documents::raster_document;

/// `(Id, Text)` of every `WORD` block of an answer, in the order it came back.
fn words(blocks: &[Value]) -> Vec<(String, String)> {
    of_type(blocks, "WORD")
        .iter()
        .map(|word| (block_id(word).to_string(), block_text(word).to_string()))
        .collect()
}

#[tokio::test]
async fn both_synchronous_paths_read_one_page_as_the_same_words() {
    let router = harness();
    // A labelled line and a line of plain words, so the page holds a field for the analysis
    // path to derive a pair from as well as words neither path reads as one.
    let lines = ["SIMPARITY LEDGER", "Account Number: 48213"];
    let set: usize = lines
        .iter()
        .map(|line| line.split_whitespace().count())
        .sum();

    let page = page_set_with(&lines, 20.0);
    let rows: &[(&str, bool, ImageFormat)] = &[
        ("drawn as the rasteriser cut it", false, ImageFormat::Png),
        ("every stroke grown a column either side", true, ImageFormat::Png),
        ("grown and submitted as a JPEG", true, ImageFormat::Jpeg),
    ];

    for (edge, grow, format) in rows.iter().copied() {
        let submitted = if grow { grown_ink(&page, 1) } else { page.clone() };
        let document = raster_document(&submitted, format);

        let (status, detected) = call(
            &router,
            "DetectDocumentText",
            &json!({ "Document": document }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {edge:?} as {format:?}: DetectDocumentText must read the page, got {status} \
             with {detected}"
        );
        let (status, analysed) = call(
            &router,
            "AnalyzeDocument",
            &json!({ "Document": document, "FeatureTypes": ["FORMS", "TABLES"] }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {edge:?} as {format:?}: AnalyzeDocument must read the page, got {status} with \
             {analysed}"
        );

        let detected_blocks = blocks_of(&detected);
        let analysed_blocks = blocks_of(&analysed);
        let read = words(&detected_blocks);
        assert_eq!(
            read.len(),
            set,
            "case {edge:?} as {format:?}: the page sets {set} words, so it must be read as that \
             many WORD blocks, got {:?}",
            read.iter().map(|(_, text)| text).collect::<Vec<_>>()
        );
        assert_eq!(
            read,
            words(&analysed_blocks),
            "case {edge:?} as {format:?}: both paths read one page as the same words, by the \
             same ids"
        );

        // And each LINE parents exactly its own words, in reading order, on both paths: that
        // is the relationship a feature block's CHILD ids are a part of.
        for blocks in [&detected_blocks, &analysed_blocks] {
            let parented: Vec<String> = of_type(blocks, "LINE")
                .iter()
                .flat_map(|line| child_ids(line))
                .collect();
            assert_eq!(
                parented,
                read.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(),
                "case {edge:?} as {format:?}: the LINE blocks together parent exactly the \
                 page's words, in reading order"
            );
        }
    }
}
