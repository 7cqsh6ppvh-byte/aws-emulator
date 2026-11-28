// SPDX-License-Identifier: CC0-1.0

//! The `TransactWriteItems` action-cap refusal is pinned by
//! `crate::transact_items_cap_refusal`, which reads it back beside the transactional READ's:
//! the clause states the member path and the bound it broke and quotes none of the submitted
//! actions, so the suite that pinned a quoted rendering of them holds nothing of its own and
//! this module declares no case.
