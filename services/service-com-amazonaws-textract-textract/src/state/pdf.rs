// SPDX-License-Identifier: CC0-1.0

//! The text of a PDF document, read out of the document's own pages.
//!
//! A PDF is one of the formats Amazon Textract names for a document
//! (`UnsupportedDocumentException`: "Documents for operations can be in PNG, JPEG,
//! PDF, or TIFF format"), and it carries its characters one of two ways. The characters
//! of a text-bearing PDF are STATED by the document, in the text objects of each page's
//! content stream, together with the font that maps the codes it shows to characters — such a
//! page needs no recogniser but a parser, and this module is that parse:
//! [`read_pages`] walks the document's page tree with the maintained `pdf-extract` crate
//! (which decodes the streams, reads the font programs and their encodings, and reports the
//! characters each page shows in reading order) and hands back one entry per page of the
//! document. A SCANNED page states no characters at all: it draws a picture of itself, and
//! the characters are in those pixels, so the picture is handed to the one recogniser every
//! raster read of this service goes through ([`pictures`]).
//!
//! What this establishes, and what it does not:
//!
//! * the text is the text the document itself carries, and the page count is the number of
//!   pages its page tree really holds, so `DocumentMetadata$Pages` and the `Block`s derived
//!   from the text describe this document;
//! * the characters of a page that STATES them are read exactly as the document states them,
//!   nothing being recognised in their place, which is why a block derived from them reports
//!   [`STATED_TEXT_CONFIDENCE`]; the characters of a page that states none and DRAWS a
//!   picture of itself instead — a scanned page — are in those pixels, and are recognised off
//!   them ([`pictures`]) exactly as a submitted raster's are;
//! * a page that neither states text nor draws a picture this reads is a page with no
//!   words — a page of the document all the same, counted as one;
//! * a document nothing can be read out of — bytes that only open like a PDF, a broken
//!   cross-reference table, a page tree with no page in it, or a document whose content is
//!   locked away — establishes no text, and is answered with the one refusal the service
//!   states for a document it cannot read ([`super::Unreadable::UnsupportedFormat`]);
//! * a document holding a page LARGER than the published page extent
//!   ([`MAX_PAGE_SIDE_POINTS`]) is a document this service does not process, and gets that
//!   same refusal before any page of it is extracted.
//!
//! ## What bounds the parse
//!
//! A PDF's content streams are COMPRESSED and its objects are a graph the caller chose the
//! shape of, so the bytes a request carries bound neither what decoding them allocates nor
//! how long it takes: the amplification is the caller's choice. Every bound below is
//! therefore applied before or WHILE the caller's bytes are expanded, never only afterwards:
//!
//! * the document is admitted only inside the published ceiling for the channel it arrived
//!   on (`super::MAX_S3_DOCUMENT_BYTES` for an object, `super::MAX_INLINE_DOCUMENT_BYTES`
//!   for inline bytes), checked in `super::read_content` before these
//!   bytes reach this module;
//! * the parse runs on a THREAD OF ITS OWN, with a stack of its own ([`PARSE_STACK_BYTES`])
//!   and a hard wall-clock stop: the request waits [`PARSE_TIME_BUDGET`] for it and no
//!   longer, whether the time went on opening the document, walking its page tree, inflating
//!   a stream or showing glyphs. A document abandoned at it is
//!   answered as the document nothing could be read out of that it is ([`past_deadline`]),
//!   since a bound on this process's own time says nothing about the document a caller could
//!   act on. At most [`MAX_PARSES_IN_FLIGHT`] of those run at once, and
//!   a parse keeps its slot until it really ends, so a document abandoned by its request
//!   costs one slot and never a thread every other caller needs;
//! * the page tree is read before any content stream is decoded, and a document of more
//!   pages than the path that submitted it processes (`super::Reads`) is refused there —
//!   one page for a synchronous operation, `super::MAX_DOCUMENT_PAGES` for an asynchronous
//!   job — as is one holding a page
//!   larger than Amazon Textract's published page extent ([`MAX_PAGE_SIDE_POINTS`]);
//! * how far the document's own streams EXPAND is then measured, against
//!   [`expansion::MAX_INFLATED_STREAM_BYTES`] and without performing the expansion, so a
//!   document whose compressed streams would inflate past that budget is refused before the
//!   parser allocates one of them ([`expansion`]);
//! * the pages are then extracted ONE AT A TIME into [`Extracted`], a sink that holds the
//!   whole document's text to [`MAX_PDF_TEXT_BYTES`] and refuses to take more: the refusal
//!   travels back through the extractor's own writer, so a document that would expand past
//!   the ceiling stops the parse it is in the middle of instead of being discovered once the
//!   text is already in memory. The deadline is checked there as the text arrives and again
//!   at every page boundary, so a document whose pages show no text at all is abandoned too;
//! * the pages that come back are held to the page and block ceilings every other document
//!   is held to (`super::bounded`), so what the service derives from them is bounded too;
//! * a parse that panics is caught here and answered as a document that could not be read,
//!   rather than taking the serving process with it.
//!
//! The one failure a caught panic could not answer is a stack overflow, which a parser
//! descending a caller's object graph by recursion would reach. This one does not: the
//! parser answers a document whose arrays nest MILLIONS of levels deep, and one whose page
//! tree is a chain of tens of thousands of nodes, as the unreadable document it is — which
//! is asserted here rather than assumed
//! (`tests::a_document_of_pathological_depth_is_answered_rather_than_fatal`), so the parse
//! needs no bound on the shape of the graph beside the ceilings above, and this module adds
//! none: a scan of the caller's syntax that refused documents Amazon Textract reads would be
//! a worse answer than the failure it guarded against.
//!
//! The work runs on the blocking pool (`super::read_document`) and on the parse thread, so
//! none of it occupies the async worker that serves health checks and other requests.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::Unreadable;

/// How far a submitted document's own streams may expand, and the measurement of it that
/// bounds what a parse of one can allocate.
pub mod expansion;

/// The pictures a page DRAWS, read off their own pixels, for a page that states no text.
pub mod pictures;

/// The bytes every PDF document starts with (`%PDF-`, the PDF file header).
///
/// A document's format comes from its own leading bytes, never from anything the request
/// declared about it, exactly as the raster sniffing beside it does
/// (`super::ocr::raster_format`).
pub const PDF_MAGIC: &[u8] = b"%PDF-";

/// The `Confidence` a block derived from a PDF's stated text reports.
///
/// `Block$Confidence` is "the confidence score that Amazon Textract has in the accuracy of
/// the recognized text", and the characters of a text-bearing PDF are not recognised at
/// all: they are the characters the document itself states, read exactly as written. There
/// is nothing measured to be less than certain about, so this is the full percentage of
/// `Percent`'s `0..=100` range — and a page read off PIXELS reports the mean score its
/// glyphs really matched at instead (`super::ocr`), never this.
pub const STATED_TEXT_CONFIDENCE: f32 = 100.0;

/// The largest a page of a document may be, on either side, in PDF points (1/72 inch) — the
/// unit a PDF states its own page box in.
///
/// AWS's Textract hard limits cap the dimensions of a PDF page at 9,000 points on a side. A
/// page larger than that is a page this service does not process, so a document holding one
/// is refused with the one sentence Amazon Textract states for a document it does not
/// process ([`over_page_extent`]) rather than read — whichever operation submitted it, since
/// the extent of a page is a fact about the document and one document answers alike on every
/// path.
pub const MAX_PAGE_SIDE_POINTS: f64 = 9_000.0;

/// How far the page tree is walked for the page box a page INHERITS, and how many indirect
/// objects a number stated through them is followed through.
///
/// A page's `/MediaBox` may be stated on the page itself or on any node above it, which the
/// page inherits it from (the PDF page tree's inheritable attributes). NOT an AWS limit: it
/// bounds the walk a caller-supplied page tree can cause per page, which a tree whose
/// `/Parent` links — or whose references — form a chain or a cycle would otherwise make
/// endless.
const MAX_PAGE_TREE_WALK: usize = 64;

/// How much text one document may yield.
///
/// NOT an AWS limit: it is this module's own ceiling on the AMPLIFICATION from the bytes a
/// request carried to what decoding them produces, and it is enforced as the text arrives
/// ([`Extracted`]) rather than once it is all in memory, so it bounds what this process
/// holds. A document whose text is larger is refused with the modelled
/// `DocumentTooLargeException` — the error that says the document is more than this service
/// takes on — rather than read in part. Set well above what the block ceiling
/// (`super::MAX_BLOCKS_PER_DOCUMENT`) lets a document be answered with, so what it refuses
/// is the pathological case and not a document the service would otherwise read.
pub const MAX_PDF_TEXT_BYTES: usize = 8 * 1024 * 1024;

/// How long one document's parse may run before the request stops waiting for it.
///
/// NOT an AWS limit: a deadline on the CPU one request can cause. It bounds the WHOLE parse
/// — the request waits this long for the parse thread and no longer — and it is also checked
/// inside the parse, at every page boundary and as the text arrives, so the work is
/// abandoned at it rather than merely stopped being waited for.
///
/// GENEROUS, and it has to be generous against the most expensive page there is: a page that
/// STATES its text is parsed in a fraction of a second, while a page that only DRAWS it is a
/// page of pixels whose characters have to be recognised off them ([`pictures`], `super::ocr`),
/// which costs seconds of CPU per page. The budget is therefore set for a document of several
/// such pages, so what it stops is a document whose structure makes the parse pathologically
/// long rather than an ordinary scanned document.
///
/// What that buys is the SYNCHRONOUS verdict: a path that processes one page
/// (`super::Reads::OnePage`) refuses a document of more off the page tree and recognises
/// nothing, so no refusal of its own depends on how fast the host that read it happened to
/// be. An ASYNCHRONOUS job reads every page of a document of up to
/// `super::MAX_DOCUMENT_PAGES`, and a scanned document of enough pages still outruns this: it
/// ends in the modelled `FAILED` state carrying the reason, which is what a job that could
/// not be finished reports. Four such parses may be in flight ([`MAX_PARSES_IN_FLIGHT`]), so
/// that is also the most blocking-pool threads this long they can hold.
pub const PARSE_TIME_BUDGET: Duration = Duration::from_secs(120);

/// How long past the parse's own deadline the request waits for the parse thread's answer.
///
/// The parse observes the same deadline from inside, so it normally answers first and with
/// the finer reason (the text ceiling, the page ceiling). This is only the margin that lets
/// it do so before the request gives up on it.
const PARSE_ANSWER_GRACE: Duration = Duration::from_secs(1);

/// How many PDF documents this process parses at once.
///
/// NOT an AWS limit: it is what keeps an ABANDONED parse from costing more than a slot. A
/// parse thread cannot be stopped from outside, so a parse its request no longer waits for
/// keeps its slot until it really ends; with this many slots, a stream of pathological
/// documents can at worst make other documents wait their turn, and can neither multiply
/// the CPU this process spends on parsing nor hold more than this many documents'
/// allocations at once.
pub const MAX_PARSES_IN_FLIGHT: usize = 4;

/// How long the wait for a free slot sleeps between looks. The wait itself is bounded by the
/// parse budget, so a document that never gets a slot is answered rather than queued.
const SLOT_WAIT_INTERVAL: Duration = Duration::from_millis(10);

/// The stack the parse thread is given.
///
/// A parse walks a caller-supplied cross-reference table, page tree, font programs and
/// content streams, so it is given a stack of its own rather than sharing the blocking
/// pool's: a known size, and a generous one.
const PARSE_STACK_BYTES: usize = 16 * 1024 * 1024;

/// What the parse thread is called, for an operator reading this process's threads.
const PARSE_THREAD_NAME: &str = "textract-pdf-parse";

/// How many pieces of text the sink takes between two readings of the clock.
///
/// The clock is read as the text arrives, but not on every piece of it: a page arrives one
/// character at a time, and the budget is a wall-clock deadline rather than a measurement,
/// so checking it this often keeps it accurate to far less than its own precision while
/// costing nothing per character. A page that shows NO text does not reach the sink at all,
/// which is why the deadline is checked at every page boundary as well.
const PIECES_PER_CLOCK_READING: u32 = 1024;

/// Parses in flight, which [`ParseSlot`] hands out and gives back.
static PARSES_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

/// Whether `bytes` declare a PDF document.
#[must_use]
pub fn is_pdf(bytes: &[u8]) -> bool {
    bytes.starts_with(PDF_MAGIC)
}

/// ONE page of a PDF document as it was read.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// The page's text: the characters the page STATES, or the ones RECOGNISED off the
    /// picture it draws when it states none.
    pub text: String,
    /// `Some` when those characters were recognised off pixels rather than stated by the
    /// document, carrying the score they were recognised with and where they were measured
    /// ([`pictures`]).
    pub drawn: Option<pictures::Drawn>,
}

/// The text of each page of the PDF document `bytes` hold, in page order, for a path that
/// processes at most `pages_at_most` of them.
///
/// A document holding more pages than the path processes is refused for its PAGE STRUCTURE,
/// which the page tree states, before any page is extracted or recognised: that is the one
/// refusal Amazon Textract states for a document it does not process
/// (`super::UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE`), and it is the document's own page count
/// that decides it.
///
/// `Err(Unreadable::UnsupportedFormat)` says no page could be read out of the document, which
/// is the one refusal Amazon Textract states for a document it cannot read — a document
/// nothing can be parsed out of, one holding a page over the published extent, one of more
/// pages than a synchronous path reads, or one whose parse was abandoned at this emulator's
/// own deadline; WHY the parse established nothing is logged for the emulator's operator
/// rather than answered, since the refusal names neither the format the document was sent in
/// nor the part of it that could not be read. `Err(Unreadable::TooLarge)` says the document is
/// over one of the SIZE ceilings this module parses inside (see the module docs), and names
/// the one it exceeded.
///
/// CPU-bound: the caller reaches this from `super::read_content`, which runs on the blocking
/// pool, and the parse itself runs on a thread of its own under a hard deadline.
pub fn read_pages(bytes: &[u8], pages_at_most: usize) -> Result<Vec<Page>, Unreadable> {
    let deadline = Instant::now() + PARSE_TIME_BUDGET;
    let slot = wait_for_slot(deadline)?;
    let document = bytes.to_vec();
    let (answers, answered) = ::std::sync::mpsc::sync_channel::<Result<Vec<Page>, Unreadable>>(1);
    let spawned = ::std::thread::Builder::new()
        .name(PARSE_THREAD_NAME.to_string())
        .stack_size(PARSE_STACK_BYTES)
        .spawn(move || {
            // Held for exactly as long as the parse really runs, so a parse nobody waits for
            // any more occupies its own slot and no other.
            let _slot = slot;
            let _ = answers.send(parse(&document, deadline, pages_at_most));
        });
    match spawned {
        Ok(_thread) => {}
        Err(error) => {
            // No thread to be had: the parse still happens, on the blocking thread this
            // already runs on, under the same deadline from inside. A document is not
            // refused for a condition of the process rather than of itself.
            ::tracing::warn!(
                error = %error,
                "the PDF parse could not be given a thread of its own, so it runs on the \
                 blocking pool"
            );
            return parse(bytes, deadline, pages_at_most);
        }
    }
    match answered.recv_timeout(
        deadline
            .saturating_duration_since(Instant::now())
            .saturating_add(PARSE_ANSWER_GRACE),
    ) {
        Ok(read) => read,
        Err(::std::sync::mpsc::RecvTimeoutError::Timeout) => {
            ::tracing::warn!("the submitted PDF document was not parsed inside the budget");
            Err(past_deadline())
        }
        // The parse thread ended without answering, which only a failure of the thread
        // itself does: nothing was established about the document.
        Err(::std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            ::tracing::warn!("parsing the submitted PDF document did not complete");
            Err(Unreadable::UnsupportedFormat)
        }
    }
}

/// The reason a document whose parse outran its deadline is refused with.
///
/// The ONE refusal Amazon Textract states for a document it cannot read a page out of
/// (`UnsupportedDocumentException` carrying `super::UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE`),
/// which is what the parse established: nothing. The budget is a bound on THIS PROCESS rather
/// than a fact about the document — the same document outruns it on a loaded host and is read
/// on an idle one — so it names no condition of the document a caller could act on, and it
/// reaches neither the error class the service states a document's SIZE with
/// (`DocumentTooLargeException`, whose triggers are the published byte and page ceilings) nor
/// the message, which is fixed text. WHY the parse was abandoned is logged for the emulator's
/// operator instead.
fn past_deadline() -> Unreadable {
    Unreadable::UnsupportedFormat
}

/// The reason a document holding a page over [`MAX_PAGE_SIDE_POINTS`] is refused with.
///
/// A page larger than the published extent is a page this service does not process, so the
/// document gets the ONE refusal Amazon Textract states for a document it does not process
/// (`super::UNSUPPORTED_DOCUMENT_FORMAT_MESSAGE`) — the same refusal a synchronous read of a
/// multi-page document gets. The extent that was read is logged for the emulator's operator
/// instead of answered, so no part of the request reaches the error surface.
fn over_page_extent() -> Unreadable {
    Unreadable::UnsupportedFormat
}

/// The `(width, height)` of a page, in PDF points, as its own `/MediaBox` states it or as it
/// INHERITS one from the page tree above it.
///
/// `None` when the document states no page box this reader can place for the page, in which
/// case the page's extent is not established and nothing is refused for it: a page is
/// refused for being over the published extent, never for a box that could not be read.
fn page_extent(document: &::lopdf::Document, page_id: (u32, u16)) -> Option<(f64, f64)> {
    let mut node = page_id;
    for _ in 0..MAX_PAGE_TREE_WALK {
        let dictionary = document.get_dictionary(node).ok()?;
        if let Ok(media_box) = dictionary.get(b"MediaBox") {
            return extent_of(document, media_box);
        }
        // Not stated here, so it is inherited from the node above this one.
        node = dictionary.get(b"Parent").ok()?.as_reference().ok()?;
    }
    None
}

/// The `(width, height)` the rectangle `media_box` spans: `[llx lly urx ury]`, in the order
/// the document states them, whichever corner each pair names.
fn extent_of(document: &::lopdf::Document, media_box: &::lopdf::Object) -> Option<(f64, f64)> {
    let array = match media_box {
        ::lopdf::Object::Array(array) => array,
        other => document
            .get_object(other.as_reference().ok()?)
            .ok()?
            .as_array()
            .ok()?,
    };
    let [left, bottom, right, top] = array.as_slice() else {
        return None;
    };
    let (left, bottom, right, top) = (
        number(document, left)?,
        number(document, bottom)?,
        number(document, right)?,
        number(document, top)?,
    );
    Some(((right - left).abs(), (top - bottom).abs()))
}

/// The number `object` states, dereferenced when the document states it indirectly.
///
/// The walk through indirect objects is BOUNDED ([`MAX_PAGE_TREE_WALK`]): a document whose
/// references point at one another in a chain or a cycle is answered as a page box this
/// reader cannot place, rather than followed without end.
fn number(document: &::lopdf::Document, object: &::lopdf::Object) -> Option<f64> {
    let mut object = object;
    for _ in 0..MAX_PAGE_TREE_WALK {
        match object {
            ::lopdf::Object::Integer(value) => return Some(*value as f64),
            ::lopdf::Object::Real(value) => return Some(f64::from(*value)),
            ::lopdf::Object::Reference(id) => object = document.get_object(*id).ok()?,
            _ => return None,
        }
    }
    None
}

/// The text of each page, with a panic in the parse answered as a document that could not be
/// read.
///
/// A parser that walks a caller-supplied cross-reference table, page tree, font programs and
/// content streams can panic on a malformed document. That is a fact about the document, so
/// the unwind is caught here rather than taking the thread's caller with it.
fn parse(
    bytes: &[u8],
    deadline: Instant,
    pages_at_most: usize,
) -> Result<Vec<Page>, Unreadable> {
    match ::std::panic::catch_unwind(|| extract(bytes, deadline, pages_at_most)) {
        Ok(extracted) => extracted,
        Err(_unwound) => {
            ::tracing::warn!("parsing the submitted PDF document did not complete");
            Err(Unreadable::UnsupportedFormat)
        }
    }
}

/// A slot for one parse, taken for as long as that parse runs.
struct ParseSlot;

impl ParseSlot {
    /// One of the [`MAX_PARSES_IN_FLIGHT`] slots, or `None` when every one of them is busy.
    fn take() -> Option<Self> {
        let mut held = PARSES_IN_FLIGHT.load(Ordering::Relaxed);
        loop {
            if held >= MAX_PARSES_IN_FLIGHT {
                return None;
            }
            match PARSES_IN_FLIGHT.compare_exchange_weak(
                held,
                held + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(Self),
                Err(now) => held = now,
            }
        }
    }
}

impl Drop for ParseSlot {
    fn drop(&mut self) {
        PARSES_IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}

/// A slot for this parse, looking again until one frees or the budget is spent.
///
/// The wait happens on the blocking pool, where a sleeping thread occupies no async worker,
/// and it is bounded by the parse budget itself: a document that never gets a slot is
/// answered rather than queued without end.
fn wait_for_slot(deadline: Instant) -> Result<ParseSlot, Unreadable> {
    loop {
        if let Some(slot) = ParseSlot::take() {
            return Ok(slot);
        }
        if Instant::now() >= deadline {
            ::tracing::warn!(
                "{MAX_PARSES_IN_FLIGHT} PDF parses were already in flight for the whole parse \
                 budget, so the submitted document was not parsed"
            );
            return Err(past_deadline());
        }
        ::std::thread::sleep(SLOT_WAIT_INTERVAL);
    }
}

/// The text of each page, extracted one page at a time under the module's ceilings.
fn extract(
    bytes: &[u8],
    deadline: Instant,
    pages_at_most: usize,
) -> Result<Vec<Page>, Unreadable> {
    let document = ::pdf_extract::Document::load_mem(bytes).map_err(|error| {
        ::tracing::debug!(
            error = %error,
            "the submitted PDF document could not be opened"
        );
        Unreadable::UnsupportedFormat
    })?;
    // The page tree first: what the document says it holds, read before any of its content
    // streams are decoded, so a document of more pages than the path that submitted it reads
    // costs the page-count check and nothing more.
    let numbered: Vec<(u32, (u32, u16))> = document.get_pages().into_iter().collect();
    if numbered.is_empty() {
        ::tracing::debug!("the submitted PDF document holds no page");
        return Err(Unreadable::UnsupportedFormat);
    }
    // More pages than the path reading it processes: a fact about the document's page
    // structure, stated by the page tree, so it is answered here rather than after every one
    // of those pages has been extracted and recognised. A synchronous operation processes one
    // page, and a document of more gets the ONE refusal Amazon Textract states for a document
    // it does not process ([`over_page_extent`], the same refusal a page over the published
    // extent gets).
    if numbered.len() > pages_at_most {
        ::tracing::debug!(
            pages = numbered.len(),
            pages_at_most,
            "the submitted PDF document holds more pages than this path processes"
        );
        return Err(Unreadable::UnsupportedFormat);
    }
    // The EXTENT of each page, read off the page tree beside the page count and before any
    // content stream is decoded: a page larger than the published limit is a fact about the
    // document, so a document holding one costs this check and nothing more.
    for (number, page_id) in &numbered {
        if let Some((width, height)) = page_extent(&document, *page_id) {
            if width > MAX_PAGE_SIDE_POINTS || height > MAX_PAGE_SIDE_POINTS {
                ::tracing::debug!(
                    page = number,
                    width,
                    height,
                    "a page of the submitted PDF document is over the published page extent"
                );
                return Err(over_page_extent());
            }
        }
    }
    // What the pages will COST to decode, measured before the first of them is extracted: a
    // content stream is inflated in one piece by the extractor below, so the budget on that
    // expansion is applied here rather than to the text it finally yields.
    expansion::within_expansion_budget(&document, deadline)?;

    let mut pages: Vec<Page> = Vec::with_capacity(numbered.len());
    let mut sink = Extracted::new(deadline);
    for (number, page_id) in numbered {
        // At every page boundary, whatever the pages before it yielded: a document whose
        // pages show no text reaches the sink's own reading of the clock never, and is
        // abandoned here instead.
        if Instant::now() >= deadline {
            ::tracing::warn!(
                page = number,
                "the submitted PDF document was not parsed inside the budget"
            );
            return Err(past_deadline());
        }
        // The extractor writes this page's characters into the sink as it reads them, so the
        // sink's refusal — the text ceiling or the deadline — stops the extraction from
        // inside it.
        let extracted = {
            let writer: &mut dyn ::std::io::Write = &mut sink;
            let mut output = ::pdf_extract::PlainTextOutput::new(writer);
            ::pdf_extract::output_doc_page(&document, &mut output, number)
        };
        // The sink's own reason stands whether or not the writer's refusal reached the
        // caller: either way nothing more of this document was taken in.
        if let Some(reason) = sink.exceeded {
            return Err(reason);
        }
        if let Err(error) = extracted {
            ::tracing::debug!(
                error = %error,
                page = number,
                "a page of the submitted PDF document could not be parsed"
            );
            return Err(Unreadable::UnsupportedFormat);
        }
        pages.push(page_of(
            &document,
            page_id,
            page_text(&sink.take_page()),
            deadline,
        )?);
    }
    Ok(pages)
}

/// One page: the text it STATES, or — for a page that states none — the characters
/// recognised off the picture it DRAWS ([`pictures`]).
///
/// A page that states text carries its characters itself, so that text is the page's and no
/// picture on it is recognised: the document says what the page says. A page that states
/// NOTHING is the scanned page, whose characters are in the pixels of what it draws — and a
/// page that neither states text nor draws a picture this reads is a page with no words,
/// counted as a page of the document all the same.
fn page_of(
    document: &::lopdf::Document,
    page_id: (u32, u16),
    stated: String,
    deadline: Instant,
) -> Result<Page, Unreadable> {
    if !stated.is_empty() {
        return Ok(Page {
            text: stated,
            drawn: None,
        });
    }
    let drawn = pictures::read_drawn(document, page_id, deadline)?;
    Ok(Page {
        text: drawn
            .as_ref()
            .map(|drawn| drawn.text.clone())
            .unwrap_or_default(),
        drawn,
    })
}

/// The text of `pages`, one entry per page and in page order.
#[must_use]
pub fn texts_of(pages: &[Page]) -> Vec<String> {
    pages.iter().map(|page| page.text.clone()).collect()
}

/// The `Confidence` a block of this document reports when nothing finer was measured for it.
///
/// A page whose characters the document STATES had nothing measured off it at all, so its
/// blocks report [`STATED_TEXT_CONFIDENCE`] — those characters are the document's own, read
/// exactly as written. A page that DREW its characters was recognised off pixels like any
/// raster, so the score reported is the one the recogniser really measured, and a document of
/// several such pages reports the mean of theirs; every line of such a page carries its own
/// measured score beside it, so this is only what a block with no line of its own reports.
#[must_use]
pub fn confidence_of(pages: &[Page]) -> f32 {
    let recognised: Vec<f32> = pages
        .iter()
        .filter_map(|page| page.drawn.as_ref())
        .map(|drawn| drawn.confidence)
        .collect();
    if recognised.is_empty() {
        return STATED_TEXT_CONFIDENCE;
    }
    recognised.iter().sum::<f32>() / recognised.len() as f32
}

/// Where the text of each page was MEASURED, index-aligned with [`texts_of`].
///
/// Empty for a document no page of which was recognised off pixels: nothing was measured on
/// any of its pages, so its blocks are laid out on the character grid. Where some page WAS
/// recognised, every page has an entry — the measurements of the ones that were recognised,
/// and the page that nothing was measured on for the ones whose characters the document
/// stated — so a page's measurements are the measurements of that page and no other.
#[must_use]
pub fn measurements_of(pages: &[Page]) -> Vec<super::MeasuredPage> {
    if pages.iter().all(|page| page.drawn.is_none()) {
        return Vec::new();
    }
    pages
        .iter()
        .map(|page| {
            page.drawn
                .as_ref()
                .map_or_else(super::MeasuredPage::default, |drawn| drawn.measured.clone())
        })
        .collect()
}

/// Where the extracted characters of a page are accumulated, and the ceilings the whole
/// document's text is accumulated under.
///
/// It is a `std::io::Write` sink because that is what the extractor writes a page's text
/// into, which is what makes the ceilings enforceable DURING the parse: the sink takes what
/// fits, and refuses the write that would take the document past the text ceiling or past
/// the deadline, which is the extractor's signal to stop reading the document. One sink
/// serves every page of a document, so its room and its reading of the clock carry across
/// the pages rather than starting again on each.
struct Extracted {
    /// The bytes of the page being extracted.
    page: Vec<u8>,
    /// How many more bytes of text this document may yield.
    room: usize,
    /// When the extraction of this document must be over.
    deadline: Instant,
    /// Why the sink stopped taking text, when it did.
    exceeded: Option<Unreadable>,
    /// Writes taken since the clock was last read (see [`PIECES_PER_CLOCK_READING`]).
    since_clock_reading: u32,
}

impl Extracted {
    /// A sink for one document's pages, taking at most [`MAX_PDF_TEXT_BYTES`] in all and
    /// only until `deadline`.
    fn new(deadline: Instant) -> Self {
        Self {
            page: Vec::new(),
            room: MAX_PDF_TEXT_BYTES,
            deadline,
            exceeded: None,
            since_clock_reading: 0,
        }
    }

    /// The text of the page just extracted, which the sink then has room for no more of.
    ///
    /// A byte the extractor wrote that is no part of a character — which a write cut in two
    /// would leave — stands for the character it could not spell.
    fn take_page(&mut self) -> String {
        let text = String::from_utf8_lossy(&self.page).into_owned();
        self.room = self.room.saturating_sub(self.page.len());
        self.page.clear();
        text
    }
}

impl ::std::io::Write for Extracted {
    fn write(&mut self, piece: &[u8]) -> ::std::io::Result<usize> {
        if self.exceeded.is_some() {
            return Err(::std::io::Error::other(
                "the document's text is over a ceiling of this emulator",
            ));
        }
        if piece.len() > self.room.saturating_sub(self.page.len()) {
            self.exceeded = Some(Unreadable::TooLarge(format!(
                "the document's text is over the {MAX_PDF_TEXT_BYTES} bytes this emulator \
                 extracts from one document"
            )));
            return Err(::std::io::Error::other(
                "the document's text is over the extraction ceiling",
            ));
        }
        self.since_clock_reading = self.since_clock_reading.saturating_add(1);
        if self.since_clock_reading >= PIECES_PER_CLOCK_READING {
            self.since_clock_reading = 0;
            if Instant::now() >= self.deadline {
                self.exceeded = Some(past_deadline());
                return Err(::std::io::Error::other(
                    "the document was not parsed inside this emulator's budget",
                ));
            }
        }
        self.page.extend_from_slice(piece);
        Ok(piece.len())
    }

    fn flush(&mut self) -> ::std::io::Result<()> {
        Ok(())
    }
}

/// One parsed page as the page's TEXT: its lines, each the words the page shows on it
/// separated by one space, and the lines that show no word at all dropped.
///
/// A PDF states no lines and no words — it places glyphs, one text-showing operator at a
/// time — so the parse reconstructs both from where those glyphs sit, and the padding it
/// emits for the gaps between them is an artefact of that reconstruction rather than text
/// the page states. What the page SAYS is its words, in reading order, one line per line,
/// which is what this reports. A character the document shows that no text can carry — a
/// control code a font mapped a code onto — separates words like any other gap.
fn page_text(page: &str) -> String {
    page.lines()
        .map(|line| {
            line.split(|character: char| character.is_whitespace() || character.is_control())
                .filter(|word| !word.is_empty())
                .collect::<Vec<&str>>()
                .join(" ")
        })
        .filter(|line| !line.is_empty())
        .collect::<Vec<String>>()
        .join("\n")
}

/// Catching a malformed document's parse needs unwinding panics: under `panic = "abort"` one
/// such document would end the serving process instead of being refused as a document that
/// could not be read. The requirement is asserted here rather than left implicit.
#[cfg(panic = "abort")]
compile_error!(
    "reading a caller-supplied PDF document relies on a panic in its parse unwinding, so this \
     crate requires panic = \"unwind\" (the default)"
);

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    /// A document of `objects` (each the body of object `n + 1`), with its own
    /// cross-reference table and trailer, so a parser reads it as the file it is.
    fn document_of(objects: &[String]) -> Vec<u8> {
        let mut bytes = b"%PDF-1.7\n".to_vec();
        let mut offsets: Vec<usize> = Vec::new();
        for (index, body) in objects.iter().enumerate() {
            offsets.push(bytes.len());
            bytes.extend(format!("{} 0 obj\n{body}\nendobj\n", index + 1).as_bytes());
        }
        let xref_at = bytes.len();
        bytes.extend(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        bytes.extend(b"0000000000 65535 f \n");
        for offset in &offsets {
            bytes.extend(format!("{offset:010} 00000 n \n").as_bytes());
        }
        bytes.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        bytes
    }

    #[test]
    fn bytes_that_only_open_like_a_pdf_hold_no_page() {
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("a header and nothing else", b"%PDF-1.7\n".to_vec()),
            (
                "a header, one object and no cross-reference table",
                b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\ntrailer\n%%EOF\n".to_vec(),
            ),
        ];
        for (case, bytes) in cases {
            let read = read_pages(&bytes, super::super::MAX_DOCUMENT_PAGES);
            assert_eq!(
                read,
                Err(Unreadable::UnsupportedFormat),
                "case {case:?}: expected no page to be read, got {read:?}"
            );
        }
    }

    /// THE REQUIREMENT behind the parse's containment: one document cannot take the serving
    /// process down. A parser that descended a caller's object graph by recursion would
    /// overflow its stack on a document like these, which no caught panic could answer — so
    /// what the parser really does with them is asserted rather than assumed.
    ///
    /// The rows span the shapes that recursion would follow: a single array nested millions
    /// of levels deep (the file's own syntax), a page tree that is a chain of tens of
    /// thousands of nodes reached by indirect reference (the traversal `get_pages` makes),
    /// and a dictionary nested as deeply as the array. Each must come back as an ANSWER —
    /// text or the modelled refusal — and the test's own thread, whose stack is far smaller
    /// than the parse thread's, is what it comes back on.
    #[test]
    fn a_document_of_pathological_depth_is_answered_rather_than_fatal() {
        /// How deeply the nested rows nest: millions of levels, which is more than a 10 MB
        /// document (`super::super::MAX_S3_DOCUMENT_BYTES`) can express in the two bytes a
        /// level of a dictionary takes.
        const LEVELS: usize = 2_000_000;
        /// How long the chained page tree is. Far more than the stack of any thread here
        /// would carry one frame per node.
        const LINKS: usize = 50_000;

        let nested = |opener: &str, closer: &str| -> Vec<u8> {
            let mut deep = String::from("<< /Type /Pages /Kids [3 0 R] /Count 1 /Deep ");
            deep.push_str(&opener.repeat(LEVELS));
            deep.push_str(&closer.repeat(LEVELS));
            deep.push_str(" >>");
            document_of(&[
                "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
                deep,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_string(),
            ])
        };
        let chained = {
            let mut objects: Vec<String> = vec!["<< /Type /Catalog /Pages 2 0 R >>".to_string()];
            for node in 0..LINKS {
                objects.push(format!(
                    "<< /Type /Pages /Kids [{} 0 R] /Count 1 >>",
                    node + 3
                ));
            }
            objects.push(format!(
                "<< /Type /Page /Parent {} 0 R /MediaBox [0 0 612 792] >>",
                LINKS + 1
            ));
            document_of(&objects)
        };
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("an array nested millions of levels deep", nested("[", "]")),
            (
                "a dictionary nested millions of levels deep",
                nested("<<", ">>"),
            ),
            ("a page tree that is a chain of nodes", chained),
        ];
        for (case, bytes) in cases {
            // Called directly, so what is asserted is the parser's own behaviour on this
            // thread rather than the parse thread's: a document that would overflow a stack
            // would end the test process instead of answering.
            let read = extract(
                &bytes,
                Instant::now() + PARSE_TIME_BUDGET,
                super::super::MAX_DOCUMENT_PAGES,
            );
            assert!(
                read.is_ok() || read.is_err(),
                "case {case:?}: the parse must answer, got {read:?}"
            );
        }
    }

    #[test]
    fn a_pages_text_is_its_words_one_line_per_line() {
        // (case, the parse's own output, the page text it states)
        let cases: &[(&str, &str, &str)] = &[
            ("one line", "RECEIPT 3307", "RECEIPT 3307"),
            (
                "padding the parse emitted for the gaps",
                "  TOTAL      42.00   ",
                "TOTAL 42.00",
            ),
            (
                "several lines, with a blank one between them",
                "Invoice 7781\n\nDue 2026-11-01\n",
                "Invoice 7781\nDue 2026-11-01",
            ),
            ("a page that shows nothing", "\n  \n", ""),
            (
                "a control code a font mapped a code onto",
                "LEDGER\u{0}48213",
                "LEDGER 48213",
            ),
        ];
        for (case, parsed, expected) in cases {
            let text = page_text(parsed);
            assert_eq!(
                &text, expected,
                "case {case:?}: expected {expected:?}, got {text:?}"
            );
        }
    }

    /// The sink takes what fits and refuses the write that would take the document past the
    /// text ceiling, keeping the reason the refusal is answered with — and its room is the
    /// DOCUMENT's, so what one page took the next cannot take again.
    #[test]
    fn the_sink_refuses_the_text_that_would_pass_its_ceiling() {
        let mut sink = Extracted::new(Instant::now() + PARSE_TIME_BUDGET);
        sink.room = 8;
        assert!(
            sink.write_all(b"12345").is_ok(),
            "text inside the ceiling must be taken"
        );
        assert_eq!(
            sink.take_page(),
            "12345",
            "a page's text is the text written for it"
        );
        assert!(
            sink.write_all(b"678").is_ok(),
            "text filling the ceiling exactly must be taken"
        );
        assert!(
            sink.write_all(b"9").is_err(),
            "text past the document's room must be refused"
        );
        assert_eq!(
            sink.take_page(),
            "678",
            "the sink keeps only what fitted on this page"
        );
        assert!(
            matches!(sink.exceeded, Some(Unreadable::TooLarge(_))),
            "the sink must say why it stopped, got {:?}",
            sink.exceeded
        );
    }

    /// And it refuses text that arrives past the deadline, for the reason a parse abandoned at
    /// the deadline is answered with: a bound on this process's own time is no statement about
    /// the document, so the document is answered as one nothing could be read out of.
    #[test]
    fn the_sink_refuses_the_text_that_arrives_past_its_deadline() {
        let mut sink = Extracted::new(Instant::now());
        let mut refused = None;
        for piece in 0..=PIECES_PER_CLOCK_READING {
            if sink.write_all(b"x").is_err() {
                refused = Some(piece);
                break;
            }
        }
        assert!(
            refused.is_some(),
            "a sink past its deadline must refuse the text that arrives, took {} bytes",
            sink.page.len()
        );
        assert_eq!(
            sink.exceeded,
            Some(Unreadable::UnsupportedFormat),
            "the sink must say why it stopped, got {:?}",
            sink.exceeded
        );
    }

    /// Only [`MAX_PARSES_IN_FLIGHT`] slots exist, each given back when its parse ends — which
    /// is what keeps an abandoned parse costing one slot and no more.
    #[test]
    fn no_more_slots_are_handed_out_than_exist() {
        let mut held: Vec<ParseSlot> = Vec::new();
        while let Some(slot) = ParseSlot::take() {
            held.push(slot);
            assert!(
                held.len() <= MAX_PARSES_IN_FLIGHT,
                "more slots were handed out than the {MAX_PARSES_IN_FLIGHT} that exist, got {}",
                held.len()
            );
        }
        assert!(
            ParseSlot::take().is_none(),
            "no slot is handed out while every one of them is held"
        );
        drop(held);
        // A slot a parse gave back can be taken again. Looked for until it can be, since
        // another parse may take the one just freed first.
        let deadline = Instant::now() + Duration::from_secs(30);
        while ParseSlot::take().is_none() {
            assert!(
                Instant::now() < deadline,
                "a slot a parse gave back must be takeable again"
            );
            ::std::thread::sleep(SLOT_WAIT_INTERVAL);
        }
    }
}
