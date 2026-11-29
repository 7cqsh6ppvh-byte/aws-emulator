// SPDX-License-Identifier: CC0-1.0

//! No check of its own: the pin this crate's manifest states for the guest's
//! arbitrary-precision arithmetic — that it is an exact `=` requirement, read over every
//! declaration form a manifest here uses — is pinned by
//! `core/router/tests/all/python_guest_integer_arithmetic_single_locked_copy.rs`, together
//! with the committed lockfile's side of the same rule, through the shared manifest and lock
//! readers of `core/router/tests/all/workspace_lockfile_covers_every_manifest.rs`.
//!
//! This file is kept as that pointer rather than as a second reading of the same manifest:
//! a requirement reader written here would be free to drift from the shared one, and the
//! rule is about the whole workspace's resolution rather than about this crate alone. What
//! the pinned arithmetic COMPUTES for a guest is this crate's own subject, and is pinned by
//! the `guest_integer_arithmetic` suite beside this file.
