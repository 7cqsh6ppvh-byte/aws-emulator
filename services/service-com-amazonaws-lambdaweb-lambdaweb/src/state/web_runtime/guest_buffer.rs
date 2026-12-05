// SPDX-License-Identifier: CC0-1.0

//! The byte container this runtime hands a request body to the revision's code in, and the
//! seam that container reads its text codings through.
//!
//! Neither is written here. The container is the `buffer` core module this emulator keeps
//! ONCE for every service that runs Node.js code
//! ([`::service_common::node_guest_modules::BUFFER_SOURCE`]) — a request body is handed to
//! the code in it and a response body is written with it, and the `Buffer` global a Node.js
//! program finds already defined is its own. The hex and base64 it converts bytes with are
//! the crates this emulator links, behind that same shared seam
//! ([`::service_common::node_guest_modules::text_codings`]).
//!
//! What IS this runtime's own is how the container reaches that seam: this runtime installs
//! its host functions and then deletes them from the global object before any of the guest's
//! code is compiled, so the seam module below is handed them as the `host` binding its core
//! modules are compiled with ([`super::node_runtime`]) rather than reading a global.

/// The `buffer` core module, mounted beside the shared pure core modules.
pub(super) use ::service_common::node_guest_modules::{BUFFER_SOURCE, CODINGS_MODULE};

/// The seam module the container requires its codings under: this runtime's own host
/// functions, which the core-module compilation hands in as `host`.
pub(super) const CODINGS_SOURCE: &str = r##"
'use strict';

exports.encode = function (coding, bytes) { return host.encode(coding, bytes); };
exports.decode = function (coding, text) { return host.decode(coding, text); };
"##;
