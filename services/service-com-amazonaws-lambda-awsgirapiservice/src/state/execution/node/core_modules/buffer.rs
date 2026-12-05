// SPDX-License-Identifier: CC0-1.0

//! `buffer`: the byte container a Node program reads and writes binary with, and the
//! `Buffer` global a managed runtime defines.
//!
//! It is not written here. The container is the `buffer` core module this emulator keeps ONCE
//! for every service that runs Node.js code
//! ([`::service_common::node_guest_modules::BUFFER_SOURCE`]), beside the pure core modules
//! this runtime already compiles from that same source ([`super::pure_modules`]), so this
//! runtime and the web function runtime cannot answer a guest differently about the same
//! documented behaviour.
//!
//! What IS this runtime's own is how that container reaches the two codings that are CODING
//! rather than language — hex and base64, in both its alphabets: the container requires them
//! as a module, and [`CODINGS_SOURCE`] below is this runtime's binding of that module to its
//! own host seam ([`super::super::digest`]), which answers from the crates this emulator
//! links.

/// `buffer`: `Buffer` as a `Uint8Array` subclass, with the encodings Node names.
pub(super) use ::service_common::node_guest_modules::{BUFFER_SOURCE, CODINGS_MODULE};

/// The seam module the container requires its codings under: this runtime's own host
/// functions, reached the way every other core module of it reaches the host.
pub(super) const CODINGS_SOURCE: &str = r##"
'use strict';

exports.encode = function (coding, bytes) {
    return globalThis.__lambdaRuntime.encode(coding, bytes);
};
exports.decode = function (coding, text) {
    return globalThis.__lambdaRuntime.decode(coding, text);
};
"##;
