// SPDX-License-Identifier: CC0-1.0

//! An EMPTY suite — the husk of a scratch reproduction, kept only because it could not be
//! deleted.
//!
//! It held a throwaway reproduction of an api-destination delivery whose target configures
//! custom request headers, written while tracing the report about those headers. What it
//! established — which headers such a request arrives with, and that it arrives at all —
//! lives in this crate's own `tests/all/api_destination_header_contract.rs`, which states the
//! rule as a table over what a target's and a connection's `HeaderParameters` name.
//!
//! What is left is this file, and only because the fixer tool set that wrote it can write a
//! file but not remove one. `automod` declares it as an empty module, which runs no test; the
//! next change to touch this directory should delete it.
