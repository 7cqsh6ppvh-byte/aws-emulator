// SPDX-License-Identifier: CC0-1.0

//! Deliberately empty. What this file was opened to measure — how large the one test target
//! that links every service of this workspace links to — is what the LINKER reports, and the
//! rule that measurement drove is asserted where the text it is about lives: in the crate that
//! embeds it, over the operations that read it. `automod` compiles every file of this
//! directory, so this one is still declared; it asserts nothing, on purpose.
