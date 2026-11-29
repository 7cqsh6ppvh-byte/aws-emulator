// SPDX-License-Identifier: CC0-1.0

//! The detail a merge that found NO type to carry leaves on the association, for the suite
//! that asserts when `lastSuccessfulMergeDate` appears
//! (`merge_date_follows_the_performed_merge`).
//!
//! A merge CARRIES the source API's type system into the Merged API, so a merge whose
//! source API holds no type has nothing to carry and is not performed: that outcome is
//! asserted over its own table in `source_api_merge_without_types`, and what lives here is
//! only the SENTENCE the service details it with, written out rather than read off the
//! service's own template so a change of wording is caught rather than followed.

use crate::source_api_association::ACCOUNT;

/// The `sourceApiAssociationStatusDetail` of a merge that found no type in the source API
/// `source_api_id`: fixed text whose variable parts are the account that holds the API the
/// merge read and that API's own `apiId`.
pub(crate) fn no_types_detail(source_api_id: &str) -> String {
    format!("There's no types found in this API (AccountID: {ACCOUNT}, ApiId: {source_api_id})")
}
