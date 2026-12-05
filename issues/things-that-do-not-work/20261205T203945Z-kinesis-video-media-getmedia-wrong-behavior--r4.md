Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 8750ff009be4b2112bd95b6cba4db980478b7a80

# GetMedia writes each chunk's AWS_KINESISVIDEO_* `Tags` element AFTER the chunk's closed Matroska Segment, so the element its own doc calls "level-1" is emitted at level 0, outside the chunk it describes

_Filed: 2026-12-05T20:39:45Z_
_Operation: GetMedia | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `8750ff009be4b2112bd95b6cba4db980478b7a80`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetMedia`'s payload framing appends the `Tags` master element carrying the five documented `AWS_KINESISVIDEO_*` values to the END of each stored chunk's bytes. But the bytes a real ingest stores are a COMPLETE Matroska document whose Segment this same crate closes: `src/service/matroska.rs`'s `standalone_document` writes the submitted header elements, the one Cluster, and then `Segment(Master::End)`, and `put_media.rs:466` stores exactly those bytes as the fragment's chunk (`chunk: cluster.document`). The handler then concatenates `fragment.chunk` followed by `kvs_tags_element(..)`, so the payload reads

    [EBML header | Segment{ … Cluster … } Segment-End] [Tags] [EBML header | Segment{ … }Segment-End] [Tags] …

and every `Tags` element sits at the TOP level of the stream, after the Segment that holds the media it describes has already been closed. The handler's own constant doc states the level this element belongs at — "Matroska `Tags` (level-1 master element)" — and level 1 in Matroska is a child of the Segment, not a sibling of it. A client that reads the payload as Matroska therefore finds the chunk's documented metadata attached to no Segment at all; only a client that byte-scans for the `Tags` id (which is what this crate's own test oracle does) sees it.

The cause is that this operation hand-writes EBML (`push_ebml_size` / `push_ebml_element` / `tags_element`) under a comment that justifies the hand-roll by claiming the crate never touches the element tree — "This module therefore carries a WRITER only: no code path in this crate parses EBML" — which the crate contradicts: `src/service/matroska.rs:128` reads every submitted container with `WebmIterator` and writes chunks back with `WebmWriter` from `webm-iterable`, a direct dependency of this crate (Cargo.toml:44). Because the hand-rolled writer appends bytes rather than writing into the tree, it has no way to place the element inside the Segment.

For context (a different crate, so quoted only as context, not as proof): the archive read plane this crate already depends on carries the tags INSIDE the Segment for the same documented reason, and states that the live and archived chunks are meant to be read "by one rule".

## Evidence

The element's level, stated by the handler itself — services/service-com-amazonaws-kinesisvideomedia-awsacuityinletservice/src/ops/get_media.rs:539-541:

    /// Matroska `Tags` (level-1 master element). Element ids are written verbatim: an id
    /// is itself already an EBML variable-size integer.
    pub const ID_TAGS: &[u8] = &[0x12, 0x54, 0xC3, 0x67];

Where the handler puts it — src/ops/get_media.rs:1115 and :1141-1152:

        // The payload: each stored chunk verbatim, followed by its own `Tags` element.
        …
                payload.extend_from_slice(&fragment.chunk);
                payload.extend_from_slice(&kvs_tags_element(
                    &fragment.fragment_number,
                    server_millis,
                    crate::state::epoch_millis(fragment.producer_timestamp),
                    token,
                    newest_server_millis.saturating_sub(server_millis),
                ));

What `fragment.chunk` IS — this crate's ingest closes the Segment before storing it — src/service/matroska.rs:282-300:

    /// `elements` as a Matroska document of its own: the submitted `header` elements, then
    /// this Cluster, then the end of the segment they sit in.
    ///
    /// The segment end is written only when the header OPENED one … and a
    /// chunk does have one, so the element is closed here.
    fn standalone_document(header: &[MatroskaSpec], elements: &[MatroskaSpec]) -> Option<Vec<u8>> {
        …
        if open_segment {
            writer.write(&MatroskaSpec::Segment(Master::End)).ok()?;
        }

and those exact bytes become the chunk `GetMedia` serves — src/service/put_media.rs:461-466:

            let Some(fragment_number) = store.ingest_fragment(
                …
                    chunk: cluster.document,

The modelled sentence the framing is written for — smithy_query(query="doc", shape="GetMediaOutput", member="Payload"):

    "The chunks that Kinesis Video Streams returns in the GetMedia call also include the
     following additional Matroska (MKV) tags: AWS_KINESISVIDEO_CONTINUATION_TOKEN …
     AWS_KINESISVIDEO_FRAGMENT_NUMBER … AWS_KINESISVIDEO_SERVER_TIMESTAMP …
     AWS_KINESISVIDEO_PRODUCER_TIMESTAMP"

— the chunks INCLUDE the tags, while here the tags follow the chunk's closed document.

The justification for the hand-rolled, placement-blind writer, contradicted by the crate itself — src/ops/get_media.rs:529-537:

    // The producer's media bytes are passed through untouched — this operation neither
    // parses nor re-muxes them — … A Matroska reader/muxer crate
    // would be the right tool for parsing or rewriting media; emitting these fixed metadata
    // blocks is the whole of the format work here, so it is written against the spec
    // directly. This module therefore carries a WRITER only: no code path in this crate
    // parses EBML.

against src/service/matroska.rs:155 (and Cargo.toml:44, `webm-iterable = "0.7"`):

    for read in WebmIterator::new(Cursor::new(body), &[]) {

Context from the plane this crate depends on, which carries the same family's tags inside the Segment — services/service-com-amazonaws-kinesisvideoarchivedmedia-awsacuityreader/src/service/chunk_metadata.rs:13-22 and :188-190:

    //! The metadata is therefore ADDED to the stored container rather than held
    //! beside it: the document is read by the maintained Matroska reader and written
    //! back by the same crate's writer, with one `Tags` element of this service's own
    //! carried into the Segment, in front of the media it describes.
    …
    //! one producer reads the archived chunks and the live ones by one rule.
    …
    /// The tags go in FRONT of the media they describe — after the Segment's own
    /// header elements and before its first Cluster

Test coverage: no test checks the nesting. The oracle asserts the stored bytes appear verbatim and then reads an element right after them — tests/all/get_media.rs:272-297 ("every chunk is its stored bytes followed by exactly one `Tags` element") — and the one real-ingest check finds tag sets by scanning the whole payload for the raw id, tests/all/put_media_ingest.rs:1975-1985:

    fn tags_of(payload: &[u8]) -> Vec<Vec<(String, String)>> {
        for offset in 0..payload.len() {
            if payload[offset..].starts_with(ID_TAGS) {

so both oracles pass whatever level the element is written at. Most suites seed opaque bytes through `put_fragment` (b"chunk-1" …), where there is no Segment at all, which is why the defect only shows on the PutMedia → GetMedia path.

## Steps to Reproduce

1. CreateStream "probe" on the Kinesis Video Streams control plane, then GetDataEndpoint(StreamName=probe, APIName=PUT_MEDIA) and GetDataEndpoint(StreamName=probe, APIName=GET_MEDIA).
2. POST /putMedia at the announced address with `x-amzn-stream-name: probe`, `x-amzn-fragment-timecode-type: ABSOLUTE`, a declared `x-amz-content-sha256`, and a well-formed Matroska container: EBML header, Segment (opened), Tracks, one Cluster with a Timestamp and one SimpleBlock. Observe the PERSISTED acknowledgement.
3. POST /getMedia at the read address with {"StreamName":"probe","StartSelector":{"StartSelectorType":"EARLIEST"}} and keep the raw response body.
4. Walk the body as EBML from offset 0: the first elements are the EBML header and the Segment, and the Segment's END element is reached (src/service/matroska.rs:297-300 wrote it) BEFORE the `Tags` element (id 0x1254C367).
5. Observe that the `Tags` element carrying AWS_KINESISVIDEO_FRAGMENT_NUMBER / SERVER_TIMESTAMP / PRODUCER_TIMESTAMP / CONTINUATION_TOKEN / MILLIS_BEHIND_NOW therefore sits at level 0, outside the Segment of the chunk it describes — although src/ops/get_media.rs:539 declares it a "level-1 master element" and GetMediaOutput$Payload says the returned chunks "include" those tags.
6. For comparison, read the same fragment through the archive plane (ListFragments then GetMediaForFragmentList): that payload carries its AWS_KINESISVIDEO_* `Tags` element inside the chunk's Segment, in front of the Cluster.
