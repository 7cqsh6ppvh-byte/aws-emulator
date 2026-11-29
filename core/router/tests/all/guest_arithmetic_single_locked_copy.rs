// SPDX-License-Identifier: CC0-1.0

//! No check of its own: the single-locked-copy rule for the Python guest's
//! arbitrary-precision arithmetic is pinned by
//! `python_guest_arithmetic_single_locked_copy` (one copy of each crate, below the release
//! line this toolchain cannot build, and no manifest requirement admitting one of those
//! releases) and by `python_guest_integer_arithmetic_single_locked_copy` (one copy at the
//! release the substrate's exact pin names), both stated through the shared readers of
//! `workspace_lockfile_covers_every_manifest`.
//!
//! This file is kept as that pointer rather than as a third reading of the same rule: those
//! readers are the ONE reading of "how many copies, at which release" in this target, and a
//! second copy of the rule beside them is free to drift from it — which is how a weaker
//! guard, passing on a lock the build cannot compile, would get written. A row this
//! workspace still needs belongs in one of the two suites above.
