// SPDX-License-Identifier: CC0-1.0

//! Deliberately empty, for the reason `all/zz_measure` is: what the walk opened here measured
//! — how many bytes of read-only data each body of embedded text costs a binary — is asserted
//! as a rule beside the text itself, in the crate that embeds it. `automod` compiles every file
//! of this directory, so this one is still declared; it asserts nothing, on purpose.
