// SPDX-License-Identifier: CC0-1.0

//! How far a submitted PDF document's own streams may EXPAND, and how that is measured.
//!
//! A PDF carries its pages compressed: the bytes a request pays for bound neither how much
//! the parser allocates when it decodes one of those streams nor how long that takes, and
//! the amplification is the submitter's choice — a deflate or LZW stream reaches about a
//! thousand times its own length, and a stream whose filter CHAIN decodes more than once
//! multiplies that again. The parser decodes a stream in ONE piece, so a bound applied to
//! what comes out of the parse ([`super::MAX_PDF_TEXT_BYTES`]) is applied after the
//! allocation it was meant to prevent.
//!
//! So the expansion is charged HERE, against one per-document budget
//! ([`MAX_INFLATED_STREAM_BYTES`]), before any page is handed to the extractor:
//!
//! * every stream of the document the parser opened is charged for ITS OWN content, which
//!   the parser holds whatever it then does with it;
//! * its `/Filter` is read as the chain the parser applies, in the declared order, and
//!   every entry this module can reproduce is MEASURED — the deflate and LZW decodes, the
//!   two that amplify by orders of magnitude and the two a PDF states a compressed stream
//!   with — each pass taking the previous pass's output, each held to the budget still
//!   unspent, and every byte it produces charged, including the bytes a decode that then
//!   FAILS had already produced;
//! * an entry the parser decodes and this module does not reproduce — the ASCII and
//!   run-length transports — is charged the most such a decode can produce and the walk
//!   goes ON, so a compressed entry behind one is charged the most a compressed decode can
//!   produce ([`WORST_CASE_EXPANSION`]) rather than escaping the budget; an entry nothing on
//!   this path decodes at all — an image codec, a crypt filter, a name this module does not
//!   know — is charged the bytes it holds and ends the walk, as it ends the parser's, so an
//!   ordinary document carrying images is still read;
//! * the measurement performs no expansion it has to hold: a pass whose output nothing
//!   after it needs is counted into a sink that holds nothing, every pass stops at the
//!   budget, and the whole walk observes the parse deadline;
//! * a document whose streams together pass the budget is refused with the modelled
//!   `DocumentTooLargeException` — the error that says the document is more than this
//!   service takes on — rather than parsed, and a document inside it is parsed knowing
//!   what its pages can cost.
//!
//! The streams are read off the object graph the parser itself produced rather than scanned
//! out of the caller's bytes: what this module bounds is exactly what that parser will
//! decode, and a reading of the document's syntax of its own could refuse a document the
//! parser reads perfectly well.

use std::borrow::Cow;
use std::io::{self, Read, Write};
use std::time::Instant;

use super::Unreadable;

/// How many bytes of stream content, decoded and undecoded together, one document may cost.
///
/// NOT an AWS limit: it is this emulator's ceiling on the AMPLIFICATION from the bytes a
/// request carried to what decoding them allocates. GENEROUS against the channel ceilings a
/// document is admitted inside (`super::super::MAX_S3_DOCUMENT_BYTES`,
/// `super::super::MAX_INLINE_DOCUMENT_BYTES`): an ordinary document's text and images
/// together expand a few times over, so what this refuses is a document whose streams are
/// chosen to expand, not a large honest one. With [`super::MAX_PARSES_IN_FLIGHT`] parses at
/// once, it is also what bounds the decoded content this process can hold at any instant.
pub const MAX_INFLATED_STREAM_BYTES: u64 = 128 * 1024 * 1024;

/// `Ok(())` when the streams of `document` together stay inside
/// [`MAX_INFLATED_STREAM_BYTES`], and the reason they do not otherwise.
///
/// `deadline` is the parse's own deadline (`super::PARSE_TIME_BUDGET`): the walk observes
/// it, so a document whose measurement outlasts the parse budget is answered — as the
/// document nothing was read out of, which is what a deadline of this process establishes
/// ([`super::past_deadline`]) — rather than measured to the end.
///
/// Holds no expansion of the document: see the module docs.
pub fn within_expansion_budget(
    document: &::lopdf::Document,
    deadline: Instant,
) -> Result<(), Unreadable> {
    let mut remaining = MAX_INFLATED_STREAM_BYTES;
    for object in document.objects.values() {
        let ::lopdf::Object::Stream(stream) = object else {
            continue;
        };
        charge_stream(&stream.dict, &stream.content, &mut remaining, deadline)?;
    }
    Ok(())
}

/// Charge the whole decode of ONE stream against `remaining`: its own content, then every
/// entry of its filter chain in the order the parser applies them.
fn charge_stream(
    dict: &::lopdf::Dictionary,
    content: &[u8],
    remaining: &mut u64,
    deadline: Instant,
) -> Result<(), Unreadable> {
    // The stream itself, which the parser holds whatever it decodes it into.
    charge(remaining, content.len() as u64)?;
    let chain = chain(dict);
    let mut carried = Carried::Bytes(Cow::Borrowed(content));
    for (index, entry) in chain.iter().enumerate() {
        if Instant::now() >= deadline {
            return Err(super::past_deadline());
        }
        match entry {
            // A filter nothing on this path decodes: the parser stops at the first one it
            // has no decoder for, so this entry's own bytes are all it ever holds and no
            // entry after it is applied at all.
            Entry::Opaque => return charge(remaining, carried.len()),
            // A filter the parser decodes and this module does not reproduce: charged what
            // such a decode can produce at most, and the walk CONTINUES on that length,
            // since the entries after it are applied to its output.
            Entry::Transport(factor) => {
                let produced = carried.len().saturating_mul(*factor);
                charge(remaining, produced)?;
                carried = Carried::Length(produced);
            }
            Entry::Measured(decode) => match carried {
                // The bytes themselves are here, so what this pass produces is MEASURED.
                Carried::Bytes(bytes) => {
                    // Only a pass another entry follows has to be HELD; the last one is
                    // counted and discarded, since nothing after it needs its bytes.
                    let keep = index + 1 < chain.len();
                    match decoded(*decode, &bytes, keep, remaining)? {
                        // Nothing more came out, so the parser gets no further either.
                        None => return Ok(()),
                        Some(produced) => carried = Carried::Bytes(Cow::Owned(produced)),
                    }
                }
                // An entry before this one was not reproduced, so there are no bytes to
                // measure: the pass is charged the MOST a decode of its kind can produce
                // from an input of that length.
                Carried::Length(length) => {
                    let produced = length.saturating_mul(WORST_CASE_EXPANSION);
                    charge(remaining, produced)?;
                    carried = Carried::Length(produced);
                }
            },
        }
    }
    Ok(())
}

/// What the next entry of a chain is applied to: the bytes of the pass before it, when this
/// module produced them, and otherwise only how many bytes that pass could have produced.
enum Carried<'a> {
    Bytes(Cow<'a, [u8]>),
    Length(u64),
}

impl Carried<'_> {
    /// How many bytes the next entry is applied to.
    fn len(&self) -> u64 {
        match self {
            Self::Bytes(bytes) => bytes.len() as u64,
            Self::Length(length) => *length,
        }
    }
}

/// Take `bytes` off the budget still unspent, or say the document is over it.
fn charge(remaining: &mut u64, bytes: u64) -> Result<(), Unreadable> {
    match remaining.checked_sub(bytes) {
        Some(left) => {
            *remaining = left;
            Ok(())
        }
        None => Err(over_expansion_bytes()),
    }
}

/// The reason a document whose streams decode past the budget is refused with.
///
/// The modelled `DocumentTooLargeException`, as the SIZE ceilings of this module answer with:
/// what the budget measures is how far the document's own streams expand, which is a fact
/// about the document and not about this process — unlike the parse deadline, which is
/// answered as a document nothing could be read out of ([`super::past_deadline`]). It names
/// the budget and nothing of the document, so no part of the request reaches the error
/// surface.
fn over_expansion_bytes() -> Unreadable {
    Unreadable::TooLarge(format!(
        "the document's streams decode past the {MAX_INFLATED_STREAM_BYTES} bytes this \
         emulator decodes for one document"
    ))
}

/// A decode this module reproduces, so what it produces is measured rather than allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decode {
    /// `FlateDecode`: the deflate stream a PDF states its compressed content with.
    Deflate,
    /// `LZWDecode`: the other compressed form a PDF states a stream with.
    Lzw,
}

/// The most a decode of a compressed stream can produce from one byte of input.
///
/// The deflate format's own ceiling: a stream of the longest matches over the largest window
/// reaches about this ratio, and LZW over 8-bit data stays inside it too. Charged only where
/// the bytes a pass would decode are not here to measure (see [`Carried::Length`]), so a
/// stream whose chain this module reproduces end to end is measured rather than bounded by
/// it.
const WORST_CASE_EXPANSION: u64 = 1032;

/// One entry of a stream's filter chain, as this module charges for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    /// A decode this module measures.
    Measured(Decode),
    /// A decode the parser performs that this module does not reproduce, charged the most
    /// such a decode can produce as a multiple of the bytes it is handed. The walk goes on
    /// past it, because the entries after it are applied to its output.
    Transport(u64),
    /// A filter nothing on this path decodes — an image codec (`DCTDecode`, `JPXDecode`,
    /// `CCITTFaxDecode`, `JBIG2Decode`), a crypt filter, a filter named indirectly, or a
    /// name this module does not know. The parser has no decoder for one, so it decodes
    /// NOTHING of such a stream: it is charged the bytes it holds and ends the walk, as it
    /// ends the parser's.
    Opaque,
}

/// The chain `dict` declares, as the entries the parser applies in order.
///
/// A PDF writes each filter by its own name or by the abbreviation the format gives it, and
/// `/Filter` carries either one name or an array of them. An entry that is not a name — a
/// filter named through a reference, a value of another type — is one this module cannot
/// read at all, so it is opaque.
fn chain(dict: &::lopdf::Dictionary) -> Vec<Entry> {
    match dict.get(b"Filter") {
        Ok(::lopdf::Object::Name(name)) => vec![entry(name.as_slice())],
        Ok(::lopdf::Object::Array(entries)) => entries
            .iter()
            .map(|entry_object| match entry_object {
                ::lopdf::Object::Name(name) => entry(name.as_slice()),
                _ => Entry::Opaque,
            })
            .collect(),
        // No `/Filter`, or one carrying nothing: the stream is its own content.
        Err(_) | Ok(::lopdf::Object::Null) => Vec::new(),
        Ok(_other) => vec![Entry::Opaque],
    }
}

/// The entry one filter name declares.
///
/// The names and their abbreviations are the filters a PDF stream is stated with: the two
/// compressed forms, which are measured; the two ASCII encodings, whose worst cases differ —
/// the hexadecimal form shrinks its input (one byte out of every two), while ASCII85 EXPANDS
/// its own abbreviation, since the `z` the format states a zero group with is one input byte
/// that decodes to four ([`ASCII85_EXPANSION`]), so an all-`z` stream comes out four times its
/// own length; the run-length form, whose one length byte can repeat the byte after it up to
/// 128 times; and the image codecs, which nothing on this path decodes.
fn entry(name: &[u8]) -> Entry {
    /// The most a run-length run expands by.
    const RUN_LENGTH_EXPANSION: u64 = 128;
    /// The most an ASCII85 decode expands by: the `z` abbreviation is one byte of input and
    /// four bytes (`00 00 00 00`) of output, which is the format's own widest ratio — the
    /// ordinary five-character group decodes to four bytes and shrinks.
    const ASCII85_EXPANSION: u64 = 4;
    match name {
        b"FlateDecode" | b"Fl" => Entry::Measured(Decode::Deflate),
        b"LZWDecode" | b"LZW" => Entry::Measured(Decode::Lzw),
        b"ASCII85Decode" | b"A85" => Entry::Transport(ASCII85_EXPANSION),
        b"ASCIIHexDecode" | b"AHx" => Entry::Transport(1),
        b"RunLengthDecode" | b"RL" => Entry::Transport(RUN_LENGTH_EXPANSION),
        _other => Entry::Opaque,
    }
}

/// Run one `decode` over `input`, charging every byte it produces — the bytes a decode that
/// then failed had already produced included.
///
/// `Some(bytes)` is that output, when `keep` asks for it because another entry of the chain
/// follows; `None` says nothing more came out, so the parser gets no further either.
fn decoded(
    decode: Decode,
    input: &[u8],
    keep: bool,
    remaining: &mut u64,
) -> Result<Option<Vec<u8>>, Unreadable> {
    let mut sink = Produced::new(*remaining, keep);
    let read = match decode {
        Decode::Deflate => inflate(input, &mut sink),
        Decode::Lzw => unpack(input, &mut sink),
    };
    // Charged before the outcome is looked at: what the decode produced is what it
    // allocated, whether or not it then failed.
    charge(remaining, sink.bytes)?;
    if !read || sink.bytes == 0 {
        return Ok(None);
    }
    Ok(sink.kept)
}

/// Inflate `input` into `sink`, as the deflate filter does.
///
/// A PDF's deflate stream carries the zlib header the format states it with; a document
/// written without one is still read by the parsers that open it, so the raw stream is tried
/// too when the zlib reading produces nothing.
fn inflate(input: &[u8], sink: &mut Produced) -> bool {
    if drain(::flate2::read::ZlibDecoder::new(input), sink) {
        return true;
    }
    if sink.bytes > 0 {
        return false;
    }
    drain(::flate2::read::DeflateDecoder::new(input), sink)
}

/// Decode `input` into `sink`, as the LZW filter does.
///
/// PDF states LZW most-significant-bit first over 8-bit data, and its `EarlyChange` default
/// of 1 is the code-size switch the TIFF form of LZW makes, which is the reading tried
/// first; a stream written the other way is tried after it when the first produced nothing.
fn unpack(input: &[u8], sink: &mut Produced) -> bool {
    use ::weezl::{decode::Decoder, BitOrder};
    /// The code width LZW over bytes starts at.
    const CODE_WIDTH: u8 = 8;

    let early = Decoder::with_tiff_size_switch(BitOrder::Msb, CODE_WIDTH)
        .into_stream(&mut *sink)
        .decode_all(input)
        .status
        .is_ok();
    if early || sink.bytes > 0 {
        return early;
    }
    Decoder::new(BitOrder::Msb, CODE_WIDTH)
        .into_stream(&mut *sink)
        .decode_all(input)
        .status
        .is_ok()
}

/// Read `reader` to its end into `sink`, answering whether it ended without failing.
fn drain(reader: impl Read, sink: &mut Produced) -> bool {
    // One byte past the budget is enough to know the decode is over it, and is all this
    // reads past it.
    let mut bounded = reader.take(sink.budget.saturating_add(1));
    io::copy(&mut bounded, sink).is_ok()
}

/// What a decode produced: the count, always, and the bytes themselves only when the pass
/// after this one needs them.
///
/// The sink refuses a write that would take the decode past the budget, which is what stops
/// a decoder from inside instead of discovering the expansion once it is already in memory.
#[derive(Debug)]
struct Produced {
    /// How many bytes the decode may produce before it is over the budget.
    budget: u64,
    /// How many it has produced.
    bytes: u64,
    /// Those bytes, for a pass another entry of the chain follows.
    kept: Option<Vec<u8>>,
}

impl Produced {
    /// A sink bounded by `budget`, holding the output only when `keep` asks it to.
    fn new(budget: u64, keep: bool) -> Self {
        Self {
            budget,
            bytes: 0,
            kept: keep.then(Vec::new),
        }
    }
}

impl Write for Produced {
    fn write(&mut self, piece: &[u8]) -> io::Result<usize> {
        self.bytes = self.bytes.saturating_add(piece.len() as u64);
        if self.bytes > self.budget {
            // Counted first, so the charge the caller takes is over the budget and the
            // document is refused for it.
            self.kept = None;
            return Err(io::Error::other(
                "the document's streams decode past a ceiling of this emulator",
            ));
        }
        if let Some(kept) = &mut self.kept {
            kept.extend_from_slice(piece);
        }
        Ok(piece.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
