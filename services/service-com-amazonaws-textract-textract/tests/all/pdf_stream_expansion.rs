// SPDX-License-Identifier: CC0-1.0

//! How far a submitted PDF's own streams may EXPAND, end to end over the wire (`awsJson1_1`,
//! `POST /` with `X-Amz-Target: Textract.<Operation>`).
//!
//! THE RULE UNDER TEST: a document is taken on for what decoding it COSTS, not only for the
//! bytes it arrived as. A PDF states its streams compressed, so a small document can ask the
//! parser to decode an arbitrarily large one: every stream's own content and every pass of
//! its filter chain is charged against the budget this emulator decodes one document inside
//! (`state::pdf::expansion::MAX_INFLATED_STREAM_BYTES`, taken from the service rather than
//! restated here), and a document whose streams together pass it is refused with the
//! modelled `DocumentTooLargeException` (HTTP 400) and no result, while a document whose
//! streams decode ordinarily is read and answers with the text it states.
//!
//! The rows differ along what the rule generalises over: how far a stream expands, which
//! filter expands it (the deflate and LZW decodes a PDF states a compressed stream with),
//! how many entries its chain applies and whether they are all ones this emulator
//! reproduces, how many streams the document spreads the expansion over, the operation that
//! read it and the channel it arrived on. Every document here is WRITTEN with the
//! `pdf-writer` crate and its streams compressed with the same deflate and LZW the format
//! states, so what is submitted is a document a PDF parser opens.

use std::io::Write;

use serde_json::{json, Value};

use crate::document_extraction::error_code;
use crate::s3_sourced_documents::{call, emulator, given_bucket, given_object, s3_document};

/// The budget a document's decoded streams are held to, from the service itself.
const MAX_INFLATED_STREAM_BYTES: u64 =
    service_com_amazonaws_textract_textract::state::pdf::expansion::MAX_INFLATED_STREAM_BYTES;

/// How many bytes one write of the padding carries, so neither this test nor the service
/// ever holds a whole expansion.
const CHUNK_BYTES: usize = 1024 * 1024;

/// A stream's `/Filter` as one deflate entry, which is how a compressed page is written.
const DEFLATE: &[&[u8]] = &[b"FlateDecode"];

/// One extra stream object a document carries beside its page: the bytes it holds, and the
/// filter chain its dictionary declares.
struct ExtraStream {
    content: Vec<u8>,
    filters: &'static [&'static [u8]],
}

/// PDF comment-line padding running to `bytes`, which is text a page's content stream may
/// carry and nothing a decoder expands further.
fn padding(bytes: u64) -> Vec<u8> {
    let mut chunk = Vec::with_capacity(CHUNK_BYTES);
    while chunk.len() + 10 <= CHUNK_BYTES {
        chunk.extend_from_slice(b"% padding\n");
    }
    let mut padded = Vec::new();
    while (padded.len() as u64) < bytes {
        padded.extend_from_slice(&chunk);
    }
    padded
}

/// `prefix` followed by padding until the whole runs to `inflated_bytes`, deflate-compressed
/// `passes` times.
///
/// Written in chunks, so the uncompressed form is never held.
fn deflated(prefix: &[u8], inflated_bytes: u64, passes: usize) -> Vec<u8> {
    let chunk = padding(CHUNK_BYTES as u64);
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(prefix).expect("the prefix compresses");
    let mut written = prefix.len() as u64;
    while written < inflated_bytes {
        encoder.write_all(&chunk).expect("the padding compresses");
        written += chunk.len() as u64;
    }
    let mut compressed = encoder.finish().expect("the stream compresses");
    for _pass in 1..passes {
        let mut again =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        again
            .write_all(&compressed)
            .expect("the compressed stream compresses again");
        compressed = again.finish().expect("the stream compresses");
    }
    compressed
}

/// Padding running to `decoded_bytes`, LZW-compressed the way a PDF states that filter:
/// most-significant-bit first over 8-bit data, with the code-size switch `EarlyChange`'s
/// default makes.
fn packed(decoded_bytes: u64) -> Vec<u8> {
    use weezl::{encode::Encoder, BitOrder};
    Encoder::with_tiff_size_switch(BitOrder::Msb, 8)
        .encode(&padding(decoded_bytes))
        .expect("the padding compresses")
}

/// A PDF of one page whose content stream inflates to `inflated_bytes` through `passes`
/// deflate passes, carrying `extra` further stream objects.
///
/// A stream's `/Filter` is written as one name for a single-entry chain and as the array the
/// format writes a chain with for more than one, so the parser applies exactly the filters
/// the document declares.
fn pdf_with_streams(inflated_bytes: u64, passes: usize, extra: &[ExtraStream]) -> Vec<u8> {
    use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str};

    /// The ISO 216 A4 page box in PDF points (1/72 inch).
    const A4: [f32; 4] = [0.0, 0.0, 595.28, 841.89];

    let catalog_id = Ref::new(1);
    let page_tree_id = Ref::new(2);
    let font_id = Ref::new(3);
    let page_id = Ref::new(4);
    let content_id = Ref::new(5);
    let font_name = Name(b"F1");

    let mut content = Content::new();
    content.begin_text();
    content.set_font(font_name, 12.0);
    content.next_line(56.0, 785.0);
    content.show(Str(b"RECEIPT 3307"));
    content.end_text();
    let drawn = content.finish();
    let page_stream = deflated(&drawn, inflated_bytes, passes);
    let page_filters: Vec<&[u8]> = (0..passes.max(1)).map(|_entry| DEFLATE[0]).collect();

    /// Writes `/Filter` as the document states the chain `filters` names.
    fn declare(stream: &mut pdf_writer::Stream<'_>, filters: &[&[u8]]) {
        if let [only] = filters {
            stream.pair(Name(b"Filter"), Name(only));
            return;
        }
        let mut declared = stream.insert(Name(b"Filter")).array();
        for filter in filters {
            declared.item(Name(filter));
        }
        declared.finish();
    }

    let mut pdf = Pdf::new();
    pdf.catalog(catalog_id).pages(page_tree_id);
    pdf.pages(page_tree_id).kids([page_id]).count(1);
    let mut page = pdf.page(page_id);
    page.parent(page_tree_id);
    page.media_box(Rect::new(A4[0], A4[1], A4[2], A4[3]));
    page.contents(content_id);
    page.resources().fonts().pair(font_name, font_id);
    page.finish();
    {
        let mut stream = pdf.stream(content_id, &page_stream);
        declare(&mut stream, &page_filters);
        stream.finish();
    }
    for (index, further) in extra.iter().enumerate() {
        let id = Ref::new(6 + i32::try_from(index).expect("a small stream count"));
        let mut stream = pdf.stream(id, &further.content);
        declare(&mut stream, further.filters);
        stream.finish();
    }
    pdf.type1_font(font_id).base_font(Name(b"Helvetica"));
    pdf.finish()
}

/// The synchronous paths a document is submitted through, with the request each needs.
fn synchronous_requests(document: &Value) -> Vec<(&'static str, Value)> {
    vec![
        (
            "DetectDocumentText",
            json!({ "Document": document.clone() }),
        ),
        (
            "AnalyzeDocument",
            json!({ "Document": document.clone(), "FeatureTypes": ["FORMS"] }),
        ),
        ("AnalyzeExpense", json!({ "Document": document.clone() })),
    ]
}

/// The two channels a document arrives on, as the `Document` member each needs.
fn channels(key: &str, bytes: &[u8]) -> Vec<(&'static str, Value)> {
    vec![
        (
            "inline Bytes",
            json!({ "Bytes": aws_smithy_types::base64::encode(bytes) }),
        ),
        ("an S3 object", s3_document(key)),
    ]
}

/// Submit `document` on both channels through every synchronous path, requiring the refusal
/// a document past the budget gets or the answer one inside it gets.
async fn assert_submitted(
    router: &smithy_server_runtime::MultiServiceRouter,
    name: &str,
    key: &str,
    document: &[u8],
    refused: bool,
) {
    assert!(
        (document.len() as u64) < MAX_INFLATED_STREAM_BYTES / 16,
        "case {name:?}: the submitted document must be SMALL in its own right, got {} bytes",
        document.len()
    );
    given_object(router, key, document).await;

    for (channel, member) in channels(key, document) {
        for (operation, request) in synchronous_requests(&member) {
            let case = format!("{name} on {channel} / {operation}");
            let (status, body) = call(router, operation, &request).await;
            if refused {
                assert_eq!(
                    status, 400,
                    "case {case:?}: a document whose streams decode past the budget must be \
                     refused, got {status} with {body}"
                );
                assert_eq!(
                    error_code(&body),
                    "DocumentTooLargeException",
                    "case {case:?}: expected DocumentTooLargeException, got {body}"
                );
                assert!(
                    body.get("Blocks").is_none() && body.get("ExpenseDocuments").is_none(),
                    "case {case:?}: a refusal must carry no result, got {body}"
                );
                continue;
            }
            assert_eq!(
                status, 200,
                "case {case:?}: a document inside the budget must be read, got {status} with \
                 {body}"
            );
            assert_eq!(
                body["DocumentMetadata"]["Pages"].as_u64(),
                Some(1),
                "case {case:?}: one page of a PDF is one page, got {body}"
            );
        }
    }
}

/// One row of the expansion table: how far the page's stream inflates, through how many
/// deflate passes, and whether the document must be refused.
struct ExpansionCase {
    case: &'static str,
    key: &'static str,
    inflated_bytes: u64,
    passes: usize,
    refused: bool,
}

#[tokio::test]
async fn a_pdf_whose_streams_expand_past_the_budget_is_refused_as_too_large() {
    let router = emulator();
    given_bucket(&router).await;

    // One byte over the budget is not expressible in a stream of whole padding lines, so a
    // row that must be refused asks for a comfortable margin past it. The rows differ along
    // how far the stream expands and along how many passes of the chain expand it: a chain
    // charged by its FIRST pass alone would let the second row through, since what that
    // pass produces is still compressed and small.
    let rows = &[
        ExpansionCase {
            case: "a stream that inflates past the budget in one pass",
            key: "expanding.pdf",
            inflated_bytes: MAX_INFLATED_STREAM_BYTES + 8 * CHUNK_BYTES as u64,
            passes: 1,
            refused: true,
        },
        ExpansionCase {
            case: "a chain of two deflate passes that together inflate past the budget",
            key: "expanding-chain.pdf",
            inflated_bytes: MAX_INFLATED_STREAM_BYTES + 8 * CHUNK_BYTES as u64,
            passes: 2,
            refused: true,
        },
        ExpansionCase {
            case: "a stream whose expansion is ordinary",
            key: "ordinary.pdf",
            inflated_bytes: CHUNK_BYTES as u64,
            passes: 1,
            refused: false,
        },
    ];

    for row in rows {
        let document = pdf_with_streams(row.inflated_bytes, row.passes, &[]);
        assert_submitted(&router, row.case, row.key, &document, row.refused).await;
    }
}

/// RULE, where the budget is spread over several streams: what is charged is every stream
/// and every pass of it, so a document cannot repeat a budget-sized decode once per stream
/// it carries. Each stream below declares a chain of two deflate entries whose FIRST pass
/// inflates to a third of the budget and whose second reads nothing — charged by its last
/// pass alone, each such stream would cost the document almost nothing.
#[tokio::test]
async fn a_document_cannot_repeat_a_large_decode_once_per_stream() {
    let router = emulator();
    given_bucket(&router).await;

    /// How far each stream's first pass inflates: three of them pass the budget together
    /// while none does on its own.
    const PER_STREAM: u64 = MAX_INFLATED_STREAM_BYTES / 3;
    /// The chain each of those streams declares: compressed ONCE, so the first pass
    /// inflates the padding and the second reads nothing of it.
    const CHAIN: &[&[u8]] = &[b"FlateDecode", b"FlateDecode"];

    let padded = |count: usize| -> Vec<ExtraStream> {
        (0..count)
            .map(|_stream| ExtraStream {
                content: deflated(b"", PER_STREAM, 1),
                filters: CHAIN,
            })
            .collect()
    };

    // Two such streams stay inside the budget and the document is read; four pass it.
    let inside = pdf_with_streams(CHUNK_BYTES as u64, 1, &padded(2));
    assert_submitted(
        &router,
        "two streams each inflating to a third of the budget",
        "spread-inside.pdf",
        &inside,
        false,
    )
    .await;

    let over = pdf_with_streams(CHUNK_BYTES as u64, 1, &padded(4));
    assert_submitted(
        &router,
        "four streams each inflating to a third of the budget",
        "spread-over.pdf",
        &over,
        true,
    )
    .await;
}

/// RULE, per FILTER: a decode this emulator reproduces is MEASURED rather than allowed for,
/// and a transport filter it does not reproduce does not hide the compressed pass behind it
/// — so the budget holds whichever filters a stream declares and in whichever order. The
/// rows are the two compressed forms a PDF states a stream with (deflate and LZW), a chain
/// whose measurable deflate entry is followed by an image codec, and the two ASCII and
/// run-length transports standing IN FRONT of a deflate pass, where an allowance for the
/// leading entry alone would admit a stream that decodes to far more than the budget.
#[tokio::test]
async fn a_decode_this_emulator_reproduces_is_measured_whatever_surrounds_it() {
    let router = emulator();
    given_bucket(&router).await;

    /// How far each row's stream decodes: comfortably past the budget.
    const PAST_BUDGET: u64 = MAX_INFLATED_STREAM_BYTES + 8 * CHUNK_BYTES as u64;

    let rows: Vec<(&str, &str, ExtraStream)> = vec![
        (
            "an LZW stream that decodes past the budget",
            "lzw.pdf",
            ExtraStream {
                content: packed(PAST_BUDGET),
                filters: &[b"LZWDecode"],
            },
        ),
        (
            "a deflate pass past the budget followed by an image codec",
            "deflate-then-image.pdf",
            ExtraStream {
                content: deflated(b"", PAST_BUDGET, 1),
                filters: &[b"FlateDecode", b"DCTDecode"],
            },
        ),
        (
            // The transports below carry the deflate stream rather than expanding it, so
            // what the parser finally inflates is the same expansion as the row above.
            "an ASCII85 transport in front of a deflate pass past the budget",
            "ascii85-then-deflate.pdf",
            ExtraStream {
                content: deflated(b"", PAST_BUDGET, 1),
                filters: &[b"ASCII85Decode", b"FlateDecode"],
            },
        ),
        (
            "a run-length transport in front of a deflate pass past the budget",
            "runlength-then-deflate.pdf",
            ExtraStream {
                content: deflated(b"", PAST_BUDGET, 1),
                filters: &[b"RunLengthDecode", b"FlateDecode"],
            },
        ),
    ];

    for (case, key, stream) in rows {
        let document = pdf_with_streams(CHUNK_BYTES as u64, 1, &[stream]);
        assert_submitted(&router, case, key, &document, true).await;
    }
}

/// RULE, the other side of the same charge: a filter nothing on this path decodes costs the
/// document only the bytes it holds, so an ordinary document carrying IMAGES — a scanned or
/// photographed receipt, which is what expense analysis is run over — is still read. The
/// stream here is megabytes of image data under each of the codecs a PDF states a picture
/// with, which a factor-based allowance would have refused as too large.
#[tokio::test]
async fn a_document_carrying_image_streams_is_still_read() {
    let router = emulator();
    given_bucket(&router).await;

    /// How much image data each row carries: megabytes, well past any per-stream allowance
    /// a factor would leave and well inside the budget as its own bytes.
    const IMAGE_BYTES: usize = 3 * 1024 * 1024;

    let rows: &[(&str, &str, &[&[u8]])] = &[
        ("a JPEG image stream", "jpeg-image.pdf", &[b"DCTDecode"]),
        (
            "a JPEG 2000 image stream",
            "jpx-image.pdf",
            &[b"JPXDecode"],
        ),
        (
            "a fax image stream",
            "ccitt-image.pdf",
            &[b"CCITTFaxDecode"],
        ),
    ];

    for (case, key, filters) in rows {
        // The bytes themselves are never decoded on this path, so what they hold does not
        // matter — only how many of them the document carries.
        let image = vec![b'\xff'; IMAGE_BYTES];
        let document = pdf_with_streams(
            CHUNK_BYTES as u64,
            1,
            &[ExtraStream {
                content: image,
                filters,
            }],
        );
        assert_submitted(&router, case, key, &document, false).await;
    }
}

/// The chain of ASCII85 entries the row below declares, and the two entries its control
/// declares: the longer one is applied to the previous entry's output each time, so the
/// stream decodes to four times its own length per entry.
static ASCII85_CHAIN: [&[u8]; 12] = [b"ASCII85Decode"; 12];
static ASCII85_PAIR: [&[u8]; 2] = [b"ASCII85Decode"; 2];

/// RULE, per TRANSPORT: an entry the parser decodes and this module does not reproduce is
/// charged the most such a decode can PRODUCE, so a filter that expands cannot escape the
/// budget by being charged as one that shrinks.
///
/// ASCII85 is the filter that does both. Its ordinary group is five characters in and four
/// bytes out, which shrinks — but the `z` the format states a group of zero bytes with is ONE
/// byte in and four out, so a stream of nothing but `z` comes out four times its own length,
/// and a chain of such entries multiplies that again each time. A kilobyte of `z` under
/// twelve entries decodes to gigabytes, which is what the budget has to refuse; the same
/// kilobyte under two entries decodes to kilobytes and is read.
#[tokio::test]
async fn an_ascii85_stream_is_charged_what_its_abbreviation_expands_to() {
    let router = emulator();
    given_bucket(&router).await;

    /// How many `z` bytes the stream holds: a kilobyte, so the document is tiny whatever its
    /// chain decodes to.
    const ZEROS: usize = 1024;

    // (case, the object key, the chain declared, whether the document must be refused)
    let rows: &[(&str, &str, &[&[u8]], bool)] = &[
        (
            "a kilobyte of ASCII85 zero groups under a chain of twelve entries",
            "ascii85-chain.pdf",
            &ASCII85_CHAIN,
            true,
        ),
        (
            "the same kilobyte under two entries",
            "ascii85-pair.pdf",
            &ASCII85_PAIR,
            false,
        ),
    ];

    for (case, key, filters, refused) in rows {
        let document = pdf_with_streams(
            CHUNK_BYTES as u64,
            1,
            &[ExtraStream {
                content: vec![b'z'; ZEROS],
                filters,
            }],
        );
        assert_submitted(&router, case, key, &document, *refused).await;
    }
}
