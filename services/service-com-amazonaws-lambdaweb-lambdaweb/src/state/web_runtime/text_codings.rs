// SPDX-License-Identifier: CC0-1.0

//! The TEXT CODINGS the guest's byte container converts bytes with, as this runtime's own
//! host functions.
//!
//! Neither coding is written here or in guest source: hex and base64 (in both its alphabets)
//! are coding rather than language, and the crates this emulator links state them. The
//! implementation is the one this emulator keeps ONCE for every service that runs Node.js
//! code ([`::service_common::node_guest_modules::text_codings`]), so this runtime and the
//! Lambda handler runtime cannot answer a guest differently about the same documented
//! behaviour; what is here is only the binding of it to this runtime's host seam
//! ([`super::install_host_seams`]), which a run reaches through the container alone and which
//! opens no file, socket or environment.

pub(super) use ::service_common::node_guest_modules::text_codings::{decode, encode};
