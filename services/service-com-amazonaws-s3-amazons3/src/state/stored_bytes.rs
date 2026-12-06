// SPDX-License-Identifier: CC0-1.0

//! The BYTES a stored object or an uploaded part holds, and how this store holds them.
//!
//! S3 copies on the SERVER: `CopyObject` and `UploadPartCopy` "copy data from an existing
//! object as data source", so the bytes of the copy are the bytes of the source and nothing
//! travels through the client. A copy of a 5 GiB object therefore costs S3 no new storage for
//! the data it names, and that is what makes assembling a large object out of repeated
//! server-side copies — the documented way to grow, move or re-key one without downloading it
//! — complete in server time.
//!
//! [`StoredBytes`] is what lets this emulator answer such a copy the same way: an immutable
//! sequence of SHARED segments. A copy clones the sequence, which shares the segments the
//! source holds rather than duplicating their bytes; a byte-range copy clones the segments the
//! range covers and clips the two at its ends; a multipart completion chains its parts'
//! sequences in part-number order. So the bytes of one upload are held once however many
//! objects and parts name them, and the memory this process holds is the bytes that really
//! arrived rather than the sum of the lengths they were copied into.
//!
//! Everything a reader needs of a body is a function of the sequence: its length is the
//! object's size, its chunks are what a digest is computed over ([`ByteChunks`]), a span of it
//! is what a ranged read answers with, and [`StoredBytes::to_vec`] materialises the one
//! response body that carries it.

use std::sync::{Arc, OnceLock};

use super::{ByteSpan, Digest, Md5, MAX_RETAINED_BYTES_TOTAL};

/// The most bytes this emulator will hold as ONE contiguous buffer: a response body, or the
/// buffer another service of this emulator reads an object into.
///
/// The same figure the whole store's memory is bounded by ([`MAX_RETAINED_BYTES_TOTAL`]), and
/// this emulator's own ceiling rather than any quota of the API: S3 serves an object of any
/// size, and so does this — in as many ranged reads as the client asks for, each of them one
/// buffer inside this bound ([`StoredBytes::read_whole`]).
pub const MAX_CONTIGUOUS_BODY_BYTES: usize = MAX_RETAINED_BYTES_TOTAL;

/// The bytes one stored object or one uploaded part holds.
///
/// Immutable: a write records a value here and nothing edits it afterwards, which is what
/// makes sharing safe — two objects that name the same bytes cannot see each other change.
/// Cloning is a reference count on the segment list, so a server-side copy costs the bytes
/// nothing.
#[derive(Clone)]
pub struct StoredBytes {
    /// The segments this value is the concatenation of, in order. Each one is a window on
    /// bytes that arrived in one write, so several segments of one value — and segments of
    /// different values — may window the same arrival.
    segments: Arc<[Segment]>,
    /// How many bytes the segments come to, kept so a length is read without walking them:
    /// it is the object's size, which every reader and every budget asks for.
    len: usize,
    /// The MD5 digest of these bytes, computed at most once and SHARED by every clone.
    ///
    /// The digest of an immutable byte sequence is a property of the bytes: the entity tag of
    /// an object and of a part is that digest ([`super::object_etag`]), and a multipart tag is
    /// the digest over its parts' digests ([`super::multipart_object_etag`]) — so a value whose
    /// bytes a copy shares has the same tag as the value it was copied from, and the digest is
    /// computed for the first reader that asks for it rather than once per copy.
    digest: Arc<OnceLock<[u8; 16]>>,
    /// The CHECKSUM of these bytes under one `ChecksumAlgorithm` value, computed at most once
    /// and shared by every clone, for the same reason the digest above is.
    ///
    /// One slot, because an object carries ONE checksum ("you can only specify one checksum
    /// algorithm per request", `PutObjectRequest$ChecksumAlgorithm`) and a multipart upload's
    /// parts all carry theirs under the algorithm "the same for all parts" the initiation
    /// settled: a second algorithm over the same bytes is computed rather than held, so the
    /// slot never says anything but the truth about the one it holds.
    checksum: Arc<OnceLock<(String, Vec<u8>)>>,
}

/// One window on bytes that arrived in a single write.
struct Segment {
    /// The arrival, held for as long as any value windows part of it.
    held: Arc<Vec<u8>>,
    /// Where in that arrival this window starts, and how many bytes of it the window carries
    /// — a byte-range copy clips its end segments rather than copying their bytes.
    start: usize,
    len: usize,
}

impl Segment {
    /// The bytes this window carries.
    fn bytes(&self) -> &[u8] {
        &self.held[self.start..self.start + self.len]
    }
}

impl StoredBytes {
    /// The empty sequence — what a write carrying no body stores.
    pub fn empty() -> Self {
        Self::of_segments(Vec::new())
    }

    /// How many bytes this value holds, which is the object's or the part's own size.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether it holds none, which is the state of a zero-byte object.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The bytes, in order, as the contiguous runs they are held in.
    ///
    /// What a digest is fed and what a materialised body is built from: a reader walks the
    /// runs instead of asking for one contiguous copy, so nothing has to allocate a second
    /// copy of a large body to read it.
    pub fn chunks(&self) -> impl Iterator<Item = &[u8]> + '_ {
        self.segments.iter().map(Segment::bytes)
    }

    /// These bytes as ONE contiguous buffer — the form a response body carries — or `None`
    /// when they are more than this process will hold as one
    /// ([`MAX_CONTIGUOUS_BODY_BYTES`]) or the allocator cannot reserve them.
    ///
    /// This is the only place a body is duplicated, because a response has to carry the bytes
    /// it answers with; a copy inside the store shares them instead ([`Self::clone`],
    /// [`Self::slice`], [`Self::concat`]).
    ///
    /// The ceiling is HERE rather than left to each caller, because a stored body reports the
    /// size the copies that assembled it give it ([`Self::len`]) while the memory it holds is
    /// the arrivals it shares ([`Self::retained_memory_bytes`]) — so a value whose bytes sit
    /// well inside every budget can still report more than one buffer may be. Every reader
    /// therefore gets a refusal it can answer with instead of an allocation this process
    /// cannot make, and the reservation is asked for rather than assumed, so a length past
    /// what is free is an answer and never an abort. A reader that wants part of such a body
    /// takes a span of it ([`Self::span`]), which is what a ranged read does.
    pub fn read_whole(&self) -> Option<Vec<u8>> {
        if self.len > MAX_CONTIGUOUS_BODY_BYTES {
            return None;
        }
        let mut whole: Vec<u8> = Vec::new();
        whole.try_reserve_exact(self.len).ok()?;
        for chunk in self.chunks() {
            whole.extend_from_slice(chunk);
        }
        Some(whole)
    }

    /// The `len` bytes of this value starting at `first`, sharing the bytes they cover.
    ///
    /// Clipped to what the value holds, so a span reaching past the end yields what is there
    /// — the callers that may not ask for such a span refuse it themselves, against the
    /// source's own size, before they get here.
    pub fn slice(&self, first: usize, len: usize) -> Self {
        let first = first.min(self.len);
        let len = len.min(self.len - first);
        // A span covering every byte IS this value, digest included: the bytes are the same
        // bytes, so nothing is re-segmented and nothing is digested again.
        if first == 0 && len == self.len {
            return self.clone();
        }
        let mut taken: Vec<Segment> = Vec::new();
        let mut skipped = 0usize;
        let mut remaining = len;
        for segment in self.segments.iter() {
            if remaining == 0 {
                break;
            }
            let end = skipped + segment.len;
            if end <= first {
                skipped = end;
                continue;
            }
            let start_in = first.saturating_sub(skipped);
            let take = (segment.len - start_in).min(remaining);
            taken.push(Segment {
                held: Arc::clone(&segment.held),
                start: segment.start + start_in,
                len: take,
            });
            remaining -= take;
            skipped = end;
        }
        Self::of_segments(taken)
    }

    /// The span `span` names of this value — what a ranged read answers with.
    pub fn span(&self, span: ByteSpan) -> Self {
        self.slice(span.first(), span.len())
    }

    /// The concatenation of `parts`, in the order given, sharing every part's bytes.
    ///
    /// What a multipart completion stores: "Amazon S3 concatenates all the parts in ascending
    /// order by part number to create a new object" (`CompleteMultipartUpload`'s own
    /// documentation), and the object's bytes are the parts' own.
    pub fn concat<'a>(parts: impl IntoIterator<Item = &'a Self>) -> Self {
        let mut segments: Vec<Segment> = Vec::new();
        for part in parts {
            for segment in part.segments.iter() {
                segments.push(Segment {
                    held: Arc::clone(&segment.held),
                    start: segment.start,
                    len: segment.len,
                });
            }
        }
        Self::of_segments(segments)
    }

    /// How many bytes of THIS PROCESS's memory this value holds, which is what the store's
    /// byte budget ([`super::MAX_RETAINED_BYTES_TOTAL`]) counts for a body.
    ///
    /// Not [`Self::len`]: that is the object's SIZE, and the size of a server-side copy is no
    /// new memory at all. What is held is each distinct arrival the segments window, counted
    /// once however many of them window it and whole, because an arrival is freed only when no
    /// value windows any of it. Two values that share an arrival each report it, which can only
    /// over-state what the store holds — never under-state it, so no body escapes the budget.
    ///
    /// The WINDOW LIST is counted too, from the second window on, because a value that windows
    /// one arrival whole is that arrival and nothing beside it. That is what keeps a body from
    /// escaping the ceiling by holding its size in structure instead of in bytes: chaining
    /// copies of copies costs an entry per window, so the budget bounds how finely a caller may
    /// cut up the bytes it shares exactly as it bounds the bytes themselves.
    pub fn retained_memory_bytes(&self) -> usize {
        // The overwhelmingly common body is one arrival, held whole.
        if let [only] = &self.segments[..] {
            return only.held.len();
        }
        let mut held: std::collections::HashSet<usize> = std::collections::HashSet::new();
        let mut bytes = self
            .segments
            .len()
            .saturating_sub(1)
            .saturating_mul(std::mem::size_of::<Segment>());
        for segment in self.segments.iter() {
            if held.insert(Arc::as_ptr(&segment.held) as usize) {
                bytes += segment.held.len();
            }
        }
        bytes
    }

    /// The MD5 digest of these bytes, computed once per value and shared by its copies.
    fn md5(&self) -> [u8; 16] {
        *self.digest.get_or_init(|| {
            let mut digest = Md5::new();
            for chunk in self.chunks() {
                digest.update(chunk);
            }
            digest.finalize().into()
        })
    }

    /// The value `segments` concatenate to, with its length summed and no digest computed yet.
    fn of_segments(segments: Vec<Segment>) -> Self {
        let len = segments.iter().map(|segment| segment.len).sum();
        Self {
            segments: Arc::from(segments),
            len,
            digest: Arc::new(OnceLock::new()),
            checksum: Arc::new(OnceLock::new()),
        }
    }
}

impl From<Vec<u8>> for StoredBytes {
    /// The bytes ONE write carried, held as the single arrival they are.
    fn from(bytes: Vec<u8>) -> Self {
        if bytes.is_empty() {
            return Self::empty();
        }
        let len = bytes.len();
        Self::of_segments(vec![Segment {
            held: Arc::new(bytes),
            start: 0,
            len,
        }])
    }
}

impl From<&[u8]> for StoredBytes {
    fn from(bytes: &[u8]) -> Self {
        Self::from(bytes.to_vec())
    }
}

impl Default for StoredBytes {
    fn default() -> Self {
        Self::empty()
    }
}

/// Only the SIZE, never the bytes: a body here can be larger than anything a log line or an
/// assertion message should carry, and what identifies it is its digest rather than its
/// content.
impl std::fmt::Debug for StoredBytes {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StoredBytes")
            .field("len", &self.len)
            .finish()
    }
}

/// Two values are equal when they hold the same bytes, however they are segmented: the
/// segmentation is how this store holds them and says nothing about the object.
impl PartialEq for StoredBytes {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.chunks().flatten().eq(other.chunks().flatten())
    }
}

impl Eq for StoredBytes {}

/// A sequence of bytes a digest can be computed over, whether it is held as one buffer or as
/// the shared segments of a [`StoredBytes`].
///
/// One trait, so every digest this service computes — an entity tag, a part's tag, a checksum
/// and the integrity check of a declared one — is computed the same way over bytes a request
/// carried and over bytes the store holds.
pub trait ByteChunks {
    /// Hand `visit` each contiguous run of these bytes, in order.
    fn for_each_chunk(&self, visit: &mut dyn FnMut(&[u8]));

    /// How many bytes there are in all.
    fn byte_len(&self) -> usize;

    /// The MD5 digest of these bytes — the value an entity tag is rendered from.
    fn md5_digest(&self) -> [u8; 16] {
        let mut digest = Md5::new();
        self.for_each_chunk(&mut |chunk| digest.update(chunk));
        digest.finalize().into()
    }

    /// The digest of these bytes under the `ChecksumAlgorithm` value `algorithm`, as `compute`
    /// computes one.
    ///
    /// The computation is handed in rather than performed here, because WHICH digest each
    /// algorithm names is the store's own reading of the model's enum
    /// ([`super::checksum_digest`]); what this adds is WHERE the answer may be held. A value
    /// the store holds keeps it, so bytes several objects and parts share are digested once
    /// however many of them ask — which is what makes a multipart upload assembled by
    /// server-side copies cost one pass over the bytes rather than one per copy.
    fn digest_under(
        &self,
        algorithm: &str,
        compute: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<Vec<u8>> {
        let _ = algorithm;
        compute()
    }
}

impl ByteChunks for [u8] {
    fn for_each_chunk(&self, visit: &mut dyn FnMut(&[u8])) {
        visit(self);
    }

    fn byte_len(&self) -> usize {
        self.len()
    }
}

impl ByteChunks for Vec<u8> {
    fn for_each_chunk(&self, visit: &mut dyn FnMut(&[u8])) {
        visit(self);
    }

    fn byte_len(&self) -> usize {
        self.len()
    }
}

/// A fixed-size buffer of bytes — what a literal `b"…"` is.
impl<const N: usize> ByteChunks for [u8; N] {
    fn for_each_chunk(&self, visit: &mut dyn FnMut(&[u8])) {
        visit(self);
    }

    fn byte_len(&self) -> usize {
        N
    }
}

/// A borrow of any of them reads the same bytes it does.
impl<B: ByteChunks + ?Sized> ByteChunks for &B {
    fn for_each_chunk(&self, visit: &mut dyn FnMut(&[u8])) {
        (*self).for_each_chunk(visit);
    }

    fn byte_len(&self) -> usize {
        (*self).byte_len()
    }

    fn md5_digest(&self) -> [u8; 16] {
        (*self).md5_digest()
    }

    fn digest_under(
        &self,
        algorithm: &str,
        compute: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<Vec<u8>> {
        (*self).digest_under(algorithm, compute)
    }
}

impl ByteChunks for StoredBytes {
    fn for_each_chunk(&self, visit: &mut dyn FnMut(&[u8])) {
        for chunk in self.chunks() {
            visit(chunk);
        }
    }

    fn byte_len(&self) -> usize {
        self.len
    }

    /// The digest this value already holds, computed once for it however many copies share
    /// its bytes.
    fn md5_digest(&self) -> [u8; 16] {
        self.md5()
    }

    /// The checksum this value already holds under `algorithm`, computed once for it however
    /// many copies share its bytes — and computed afresh for a SECOND algorithm over the same
    /// bytes, which the one slot does not hold.
    fn digest_under(
        &self,
        algorithm: &str,
        compute: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<Vec<u8>> {
        if let Some((held, digest)) = self.checksum.get() {
            if held == algorithm {
                return Some(digest.clone());
            }
            return compute();
        }
        let digest = compute()?;
        let _ = self
            .checksum
            .set((algorithm.to_string(), digest.clone()));
        Some(digest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sequence built one way holds the same bytes whichever way it is read.
    #[test]
    fn a_value_reads_back_the_bytes_it_was_built_from() {
        for (case, built, expected) in [
            ("one write", StoredBytes::from(b"abcdef".to_vec()), &b"abcdef"[..]),
            ("no bytes at all", StoredBytes::empty(), &b""[..]),
            (
                "three parts chained",
                StoredBytes::concat([
                    &StoredBytes::from(b"ab".to_vec()),
                    &StoredBytes::from(b"cd".to_vec()),
                    &StoredBytes::from(b"ef".to_vec()),
                ]),
                &b"abcdef"[..],
            ),
            (
                "a span of a chain",
                StoredBytes::concat([
                    &StoredBytes::from(b"ab".to_vec()),
                    &StoredBytes::from(b"cd".to_vec()),
                    &StoredBytes::from(b"ef".to_vec()),
                ])
                .slice(1, 4),
                &b"bcde"[..],
            ),
            (
                "a span of a span",
                StoredBytes::from(b"abcdef".to_vec()).slice(1, 4).slice(1, 2),
                &b"cd"[..],
            ),
            (
                "a span past the end",
                StoredBytes::from(b"abcdef".to_vec()).slice(4, 99),
                &b"ef"[..],
            ),
        ] {
            assert_eq!(
                built.read_whole(),
                Some(expected.to_vec()),
                "case {case:?}: expected {expected:?}, got {:?}",
                built.read_whole()
            );
            assert_eq!(
                built.len(),
                expected.len(),
                "case {case:?}: expected length {}, got {}",
                expected.len(),
                built.len()
            );
            assert_eq!(
                built.md5_digest(),
                <[u8] as ByteChunks>::md5_digest(expected),
                "case {case:?}: the digest is the digest of those bytes"
            );
        }
    }

    /// RULE: a copy holds the bytes it shares and no bytes of its own, whatever size it
    /// reports — which is what makes a server-side copy of a large object cost the bytes
    /// nothing — and the window list it holds beside them is counted too.
    #[test]
    fn a_copy_shares_the_memory_of_what_it_copies() {
        let arrival = StoredBytes::from(vec![7u8; 1024]);
        // `arrivals` is what the value's bytes really come to; the memory it reports is that,
        // plus the list of windows over them, which is a handful of bytes per window.
        for (case, value, size, arrivals, windows) in [
            ("the arrival itself", arrival.clone(), 1024, 1024, 1),
            (
                "four copies chained",
                StoredBytes::concat([&arrival, &arrival, &arrival, &arrival]),
                4096,
                1024,
                4,
            ),
            (
                "a span of a chain of copies",
                StoredBytes::concat([&arrival, &arrival]).slice(512, 1024),
                1024,
                1024,
                2,
            ),
            (
                "a chain of two arrivals",
                StoredBytes::concat([&arrival, &StoredBytes::from(vec![9u8; 16])]),
                1040,
                1040,
                2,
            ),
        ] {
            assert_eq!(
                value.len(),
                size,
                "case {case:?}: expected size {size}, got {}",
                value.len()
            );
            let held = value.retained_memory_bytes();
            assert!(
                held >= arrivals,
                "case {case:?}: the memory held is at least the {arrivals} bytes that arrived, \
                 got {held}"
            );
            assert!(
                held <= arrivals + windows * 64,
                "case {case:?}: the memory held is those {arrivals} bytes and the {windows} \
                 windows over them, never the {size} bytes the value reports, got {held}"
            );
        }
    }

    /// Equality is over the bytes, not over how they are segmented.
    #[test]
    fn equality_is_over_the_bytes() {
        let chained = StoredBytes::concat([
            &StoredBytes::from(b"abc".to_vec()),
            &StoredBytes::from(b"def".to_vec()),
        ]);
        assert_eq!(
            chained,
            StoredBytes::from(b"abcdef".to_vec()),
            "case \"one write against a chain\": the same bytes are equal"
        );
        assert_ne!(
            chained,
            StoredBytes::from(b"abcdeg".to_vec()),
            "case \"a differing last byte\": different bytes are not equal"
        );
        assert_ne!(
            chained,
            StoredBytes::from(b"abcde".to_vec()),
            "case \"a shorter value\": different lengths are not equal"
        );
    }
}
