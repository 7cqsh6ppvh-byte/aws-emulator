// SPDX-License-Identifier: CC0-1.0

//! The per-fragment metadata a served archive chunk carries, written into the
//! Matroska document the chunk IS.
//!
//! A chunk this plane hands back is not the producer's bytes alone: Kinesis
//! Video Streams states, for the payload of the fragment-media read, that the
//! chunks it returns "also include the following additional Matroska (MKV)
//! tags" — the fragment's number and its two recorded timestamps — so a client
//! that reads a chunk's tags learns which fragment those frames came from and
//! when the archive stamped it, without a second call.
//!
//! The metadata is therefore ADDED to the stored container rather than held
//! beside it: the document is read by the maintained Matroska reader and written
//! back by the same crate's writer, with one `Tags` element of this service's own
//! carried into the Segment, in front of the media it describes. Nothing the
//! producer wrote is dropped, so the frames, the track declarations and the
//! timecode scale of the served chunk are the archived ones.
//!
//! A timestamp tag states the instant in epoch MILLISECONDS, the unit the live
//! chunks of the same stream state their `AWS_KINESISVIDEO_*` timestamps in, so
//! one producer reads the archived chunks and the live ones by one rule.

use ::std::io::Cursor;

use ::webm_iterable::matroska_spec::{Master, MatroskaSpec};
use ::webm_iterable::{WebmIterator, WebmWriter};

use crate::state::{epoch_millis, StoredFragment};
/// The tag naming the fragment a chunk carries: "AWS_KINESISVIDEO_FRAGMENT_NUMBER
/// - Fragment number returned in the chunk."
pub(crate) const FRAGMENT_NUMBER_TAG: &str = "AWS_KINESISVIDEO_FRAGMENT_NUMBER";

/// The tag naming when the service received the fragment:
/// "AWS_KINESISVIDEO_SERVER_SIDE_TIMESTAMP - Server-side timestamp of the
/// fragment."
pub(crate) const SERVER_SIDE_TIMESTAMP_TAG: &str = "AWS_KINESISVIDEO_SERVER_SIDE_TIMESTAMP";

/// The tag naming when the producer stamped it:
/// "AWS_KINESISVIDEO_PRODUCER_SIDE_TIMESTAMP - Producer-side timestamp of the
/// fragment."
pub(crate) const PRODUCER_SIDE_TIMESTAMP_TAG: &str = "AWS_KINESISVIDEO_PRODUCER_SIDE_TIMESTAMP";

/// Every tag name this service writes into a served chunk, so a chunk that
/// already carries them is re-served with one set rather than two.
pub(crate) const METADATA_TAG_NAMES: &[&str] = &[
    FRAGMENT_NUMBER_TAG,
    SERVER_SIDE_TIMESTAMP_TAG,
    PRODUCER_SIDE_TIMESTAMP_TAG,
];

/// The most EBML elements one served chunk is read for: the step budget of that
/// read, so the work one request can ask for is bounded whatever shape the
/// stored tree has. One chunk is a header and one Cluster of frames, so no media
/// an ingest plane wrote reaches it.
const MAX_ELEMENTS_PER_CHUNK: usize = 100_000;

/// One fragment as the chunk writer reads it: its archived container and the
/// metadata the archive recorded for it.
///
/// OWNED, so the chunks are assembled with no lock held on the archive the
/// fragments came out of — reading a container and writing the metadata into it
/// is work for a blocking task, not for the async worker or the store's guard.
#[derive(Debug)]
pub(crate) struct ChunkSource {
    /// The fragment number, the value the fragment-number tag states.
    fragment_number: String,
    /// The instant the service received the fragment, in epoch milliseconds.
    server_millis: i64,
    /// The instant the producer stamped it at, in epoch milliseconds.
    producer_millis: i64,
    /// Its archived media — a Matroska document of its own.
    media: Vec<u8>,
}

impl ChunkSource {
    /// What the chunk writer reads of one archived fragment.
    pub(crate) fn of(fragment: &StoredFragment) -> Self {
        Self {
            fragment_number: fragment.fragment_number.clone(),
            server_millis: epoch_millis(fragment.server_timestamp),
            producer_millis: epoch_millis(fragment.producer_timestamp),
            media: fragment.media.clone(),
        }
    }
}

/// One served chunk: the fragment's archived Matroska document with this
/// service's own metadata tags in it.
///
/// Media that does not READ as a Matroska document is served exactly as it was
/// archived: there is no element tree to carry a tag in, and an archive a
/// producer wrote is served rather than judged — the requirements this plane puts
/// on media it looks INSIDE are the business of the operations that mux it
/// ([`crate::service::media_requirements`]), not of the one that hands the
/// stored chunks back.
pub(crate) fn chunk_with_metadata(source: &ChunkSource) -> Vec<u8> {
    read_elements(&source.media)
        .and_then(|elements| {
            write_chunk(&elements, &metadata_tags(source), source.media.len())
        })
        .unwrap_or_else(|| source.media.clone())
}

/// The chunks of `sources`, in the order given, or `Err(total)` when they would
/// exceed `ceiling` bytes.
///
/// The ceiling is checked on the ASSEMBLED bytes, because the metadata adds to
/// every chunk it is written into; what bounds the work itself is the caller,
/// which checks the stored bytes of the fragments it names against the same
/// ceiling before it reads one of them out of the archive.
pub(crate) fn chunked_payload(sources: &[ChunkSource], ceiling: usize) -> Result<Vec<u8>, usize> {
    let archived = sources
        .iter()
        .fold(0usize, |sum, source| sum.saturating_add(source.media.len()));
    let mut payload: Vec<u8> = Vec::with_capacity(archived);
    for source in sources {
        payload.extend_from_slice(&chunk_with_metadata(source));
    }
    if payload.len() > ceiling {
        return Err(payload.len());
    }
    Ok(payload)
}

/// The `SimpleTag` elements one fragment's metadata is carried in: its number
/// and its two timestamps, in the order the payload documentation lists them.
///
/// A tag value is TEXT, and a timestamp is stated in the unit the live chunks of
/// the same stream state theirs in — the epoch milliseconds the media plane's
/// own `AWS_KINESISVIDEO_*` timestamps carry — so one producer reads both planes
/// by one rule, at the millisecond precision the archive records.
fn metadata_tags(source: &ChunkSource) -> Vec<MatroskaSpec> {
    [
        (FRAGMENT_NUMBER_TAG, source.fragment_number.clone()),
        (SERVER_SIDE_TIMESTAMP_TAG, source.server_millis.to_string()),
        (
            PRODUCER_SIDE_TIMESTAMP_TAG,
            source.producer_millis.to_string(),
        ),
    ]
    .into_iter()
    .flat_map(|(name, value)| simple_tag(name, value))
    .collect()
}

/// One `SimpleTag` of a Matroska `Tag`: the name the metadata is read by and its
/// value, as the UTF-8 string a `TagString` carries.
fn simple_tag(name: &str, value: String) -> Vec<MatroskaSpec> {
    vec![
        MatroskaSpec::SimpleTag(Master::Start),
        MatroskaSpec::TagName(name.to_string()),
        MatroskaSpec::TagString(value),
        MatroskaSpec::SimpleTag(Master::End),
    ]
}

/// The elements of one archived chunk, in document order, or `None` when those
/// bytes are not a Matroska document this can write into.
///
/// The container is read by the maintained Matroska reader: the element tree, its
/// variable-size integers and every element's own value are that crate's
/// business. What this requires of the tree is that it CLOSES the Segment its
/// media sits in — a document the metadata has a place in and that can be written
/// back whole. An archived chunk is such a document (the ingest plane closes the
/// Segment of every chunk it writes); bytes that are not are served as they were
/// archived rather than rewritten into a document that states less than they do.
fn read_elements(media: &[u8]) -> Option<Vec<MatroskaSpec>> {
    let mut elements: Vec<MatroskaSpec> = Vec::new();
    for read in WebmIterator::new(Cursor::new(media), &[]) {
        if elements.len() >= MAX_ELEMENTS_PER_CHUNK {
            return None;
        }
        elements.push(read.ok()?);
    }
    let opens = elements
        .iter()
        .any(|element| matches!(element, MatroskaSpec::Segment(Master::Start)));
    let closes = elements
        .iter()
        .any(|element| matches!(element, MatroskaSpec::Segment(Master::End)));
    (opens && closes).then_some(elements)
}

/// `elements` written back as one Matroska document with `tags` carried in its
/// Segment, or `None` when the writer refuses them.
///
/// The tags go in FRONT of the media they describe — after the Segment's own
/// header elements and before its first Cluster — so a client reading the stream
/// forwards knows which fragment a frame belongs to by the time it reads one.
/// Metadata this service already wrote is REPLACED rather than repeated, so a
/// chunk served twice carries one set of tags: a `SimpleTag` naming one of them
/// gives way to the one written here, and everything else the producer wrote
/// stays where it wrote it. A `Tags` master left with no group of the producer's
/// goes with them, so no empty one is written.
///
/// `archived` is how many bytes the stored document holds, the allocation hint
/// for the written one.
fn write_chunk(
    elements: &[MatroskaSpec],
    tags: &[MatroskaSpec],
    archived: usize,
) -> Option<Vec<u8>> {
    let mut written: Vec<u8> = Vec::with_capacity(archived);
    {
        let mut writer = WebmWriter::new(&mut written);
        let mut carried = false;
        // The elements of one `Tag` group, held until its end says whether the
        // group is this service's own metadata (dropped, because it is written
        // again below) or the producer's (written through).
        let mut group: Option<Vec<MatroskaSpec>> = None;
        // The children of the `Tags` master currently open, held with a count of
        // the `Tag` groups among them that survived: a master whose every group
        // was this service's own carries nothing, and an empty `Tags` element is
        // not what the producer wrote.
        let mut master: Option<(Vec<MatroskaSpec>, usize)> = None;
        for element in elements {
            if !carried && at_insertion_point(element) {
                write_tags(&mut writer, tags)?;
                carried = true;
            }
            match element {
                MatroskaSpec::Tags(Master::Start) => master = Some((Vec::new(), 0)),
                MatroskaSpec::Tags(Master::End) => {
                    let (children, groups) = master.take().unwrap_or_default();
                    if groups > 0 {
                        writer.write(&MatroskaSpec::Tags(Master::Start)).ok()?;
                        for inner in &children {
                            writer.write(inner).ok()?;
                        }
                        writer.write(element).ok()?;
                    }
                }
                MatroskaSpec::Tag(Master::Start) => group = Some(vec![element.clone()]),
                MatroskaSpec::Tag(Master::End) => {
                    let mut held = group.take().unwrap_or_default();
                    held.push(element.clone());
                    if let Some(kept) = producer_group(&held) {
                        match master.as_mut() {
                            Some((children, groups)) => {
                                children.extend(kept);
                                *groups += 1;
                            }
                            None => {
                                for inner in &kept {
                                    writer.write(inner).ok()?;
                                }
                            }
                        }
                    }
                }
                _ => match (group.as_mut(), master.as_mut()) {
                    (Some(held), _) => held.push(element.clone()),
                    (None, Some((children, _))) => children.push(element.clone()),
                    (None, None) => writer.write(element).ok()?,
                },
            }
        }
        // A `Tag` or `Tags` the document never closed is a tree the reader would
        // not have yielded; nothing is left to write for it.
        if group.is_some() || master.is_some() {
            return None;
        }
        if !carried {
            return None;
        }
    }
    Some(written)
}

/// Whether `element` is where the metadata is carried in: the first element of
/// the Segment that is media or that closes it.
fn at_insertion_point(element: &MatroskaSpec) -> bool {
    matches!(
        element,
        MatroskaSpec::Cluster(Master::Start) | MatroskaSpec::Segment(Master::End)
    )
}

/// One `Tag` group of the stored document with this service's own metadata taken
/// out of it, or `None` when the group carried nothing else.
///
/// Decided per `SimpleTag`, not per group: a producer may group its own tags
/// beside one spelled like this service's, and only the ones written again below
/// give way — everything else the producer wrote is carried through, in the order
/// and at the place it wrote it.
fn producer_group(held: &[MatroskaSpec]) -> Option<Vec<MatroskaSpec>> {
    let mut kept: Vec<MatroskaSpec> = Vec::with_capacity(held.len());
    // The `SimpleTag` subtree currently open, and how deep it nests: a
    // `SimpleTag` may carry `SimpleTag`s of its own, and the whole subtree stands
    // or falls with the name it states.
    let mut open: Vec<MatroskaSpec> = Vec::new();
    let mut depth = 0usize;
    let mut carried = 0usize;
    for element in held {
        match element {
            MatroskaSpec::SimpleTag(Master::Start) => {
                depth += 1;
                open.push(element.clone());
            }
            MatroskaSpec::SimpleTag(Master::End) if depth > 0 => {
                open.push(element.clone());
                depth -= 1;
                if depth == 0 {
                    if !is_metadata_tag(&open) {
                        carried += 1;
                        kept.append(&mut open);
                    }
                    open.clear();
                }
            }
            _ if depth > 0 => open.push(element.clone()),
            _ => kept.push(element.clone()),
        }
    }
    // A `Tag` whose every `SimpleTag` is this service's own carries nothing of the
    // producer's, so it goes with them rather than staying as an empty group.
    (carried > 0).then_some(kept)
}

/// Whether one `SimpleTag` subtree states a name this service writes.
fn is_metadata_tag(subtree: &[MatroskaSpec]) -> bool {
    subtree.iter().any(|element| match element {
        MatroskaSpec::TagName(name) => METADATA_TAG_NAMES.contains(&name.as_str()),
        _ => false,
    })
}

/// Write the one `Tags` element this service's metadata is carried in.
///
/// Its `Tag` states empty `Targets`, which is how Matroska says a tag describes
/// the whole Segment — here, the one fragment a chunk carries.
fn write_tags(writer: &mut WebmWriter<&mut Vec<u8>>, tags: &[MatroskaSpec]) -> Option<()> {
    let mut element_tree: Vec<MatroskaSpec> = vec![
        MatroskaSpec::Tags(Master::Start),
        MatroskaSpec::Tag(Master::Start),
        MatroskaSpec::Targets(Master::Start),
        MatroskaSpec::Targets(Master::End),
    ];
    element_tree.extend(tags.iter().cloned());
    element_tree.push(MatroskaSpec::Tag(Master::End));
    element_tree.push(MatroskaSpec::Tags(Master::End));
    for element in &element_tree {
        writer.write(element).ok()?;
    }
    Some(())
}
