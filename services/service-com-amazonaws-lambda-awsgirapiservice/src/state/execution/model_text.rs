// SPDX-License-Identifier: CC0-1.0

//! A body of text this crate embeds, held COMPRESSED until something reads it.
//!
//! Two of them are large. A call a running function makes to another service is bound by that
//! service's own model, so this crate embeds the model file each of those services' emulators
//! is generated from; and a guest asking what a module of the interpreter's standard library is
//! written as is answered out of that library's own sources (`build.rs` takes both in). Each is
//! megabytes of text, the read-only data of every binary this crate is linked into pays for all
//! of it, and an invocation that calls no service and raises nowhere inside the library reads
//! not a byte.
//!
//! So what the build puts into the binary is each body as one DEFLATE stream, and [`ModelText`]
//! is the handle onto it: the text is inflated at most once per stream per process, on the
//! first read, and kept for every later one. What a reader gets back is the document itself,
//! byte for byte — the same text an uncompressed embed would have handed it — so nothing read
//! out of one depends on how it was carried into the build.

use std::io::Read as _;
use std::sync::OnceLock;

/// One embedded document: the compressed stream the build wrote, where the inflated text is
/// kept, and how long that text is.
///
/// Constructed by the tables `build.rs` renders — one entry per service whose model a call may
/// be bound by, and one for the interpreter's standard library — each with its OWN holder, so a
/// document read is inflated once and a document nothing reads is never inflated.
#[derive(Debug, Clone, Copy)]
pub struct ModelText {
    /// The document as one DEFLATE stream.
    deflated: &'static [u8],
    /// Where the inflated document is kept, for every read after the first.
    text: &'static OnceLock<String>,
    /// How many bytes the document inflates to, so the one inflation allocates once.
    length: usize,
}

impl ModelText {
    /// The handle onto `deflated`, inflating into `text`.
    #[must_use]
    pub const fn new(
        deflated: &'static [u8],
        text: &'static OnceLock<String>,
        length: usize,
    ) -> Self {
        Self {
            deflated,
            text,
            length,
        }
    }

    /// The document, inflating it on the first read.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.text
            .get_or_init(|| {
                let mut inflated = String::with_capacity(self.length);
                ::flate2::read::DeflateDecoder::new(self.deflated)
                    .read_to_string(&mut inflated)
                    .expect("a document inflates from the stream this crate's build wrote");
                inflated
            })
            .as_str()
    }

    /// A handle onto `text`, compressed the way this crate's build compresses a document: the
    /// constructor a unit test standing on a document written inline uses, so what it reads
    /// goes through the same inflation a served call's model does.
    #[cfg(test)]
    #[must_use]
    pub fn compressed(text: &str) -> Self {
        Self::new(
            Box::leak(deflate(text.as_bytes()).into_boxed_slice()),
            Box::leak(Box::new(OnceLock::new())),
            text.len(),
        )
    }
}

/// `bytes` as one DEFLATE stream, the way this crate's build writes one.
#[cfg(test)]
fn deflate(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write as _;

    let mut encoder =
        ::flate2::write::DeflateEncoder::new(Vec::new(), ::flate2::Compression::best());
    encoder.write_all(bytes).expect("the compressor takes it");
    encoder.finish().expect("the stream completes")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A handle hands back the document the build compressed, however large it is and however
    /// many times it is read: the text is the model's own, and the second read is the same
    /// text as the first.
    ///
    /// The rows differ in what the document is — empty, a short one, one that is longer than
    /// the compressor's window, and one whose bytes do not repeat — because what a handle
    /// carries is a stream rather than a string.
    #[test]
    fn a_handle_hands_back_the_document_it_was_built_from() {
        let short = "{}".to_string();
        let repetitive = "{\"shapes\":{}}".repeat(8_000);
        let varied: String = (0..40_000u32).map(|at| format!("{at:x}")).collect();
        let cases: [(&str, String); 4] = [
            ("an empty document", String::new()),
            ("a short document", short),
            ("a document longer than one compression window", repetitive),
            ("a document whose bytes do not repeat", varied),
        ];
        for (case, document) in cases {
            let model = ModelText::compressed(&document);
            let first = model.as_str();
            assert_eq!(
                first, document,
                "case {case:?}: expected the document the build compressed, got {} byte(s)",
                first.len()
            );
            let second = model.as_str();
            assert_eq!(
                second, document,
                "case {case:?}: expected every read to hand back the same document, got {} \
                 byte(s)",
                second.len()
            );
            assert!(
                std::ptr::eq(first.as_ptr(), second.as_ptr()),
                "case {case:?}: expected the document to be inflated once and kept"
            );
        }
    }
}
