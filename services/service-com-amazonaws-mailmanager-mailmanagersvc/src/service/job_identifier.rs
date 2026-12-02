// SPDX-License-Identifier: CC0-1.0

//! WHICH input member each operation of this service addresses one of its JOBS by.
//!
//! Every job this service mints is addressed by one member, and the model spells it per
//! resource: an archive export's `ExportId`, an archive search's `SearchId`, an address-list
//! import job's `JobId`. The set is stated once here, so the refusal that names the member
//! ([`super::identifier_refusal`]) and any later reader of it cannot disagree about which
//! member an operation takes its job by.

/// Every operation that addresses a job of this service by an identifier, against the member
/// it takes that identifier through, as the model spells it
/// (`smithy_query(query="operation",operation="GetArchiveExport,StopArchiveExport,GetArchiveSearch,GetArchiveSearchResults,StopArchiveSearch,GetAddressListImportJob,StartAddressListImportJob,StopAddressListImportJob")`).
///
/// Implemented or still scaffolded: which member addresses the job is a property of the INPUT
/// SHAPE, so it does not wait for the handler. `GetArchiveMessage` and
/// `GetArchiveMessageContent` are not here: their `ArchivedMessageId` declares no constraint
/// at all, so no value of it is outside one and the framework refuses none of them.
const JOB_IDENTIFIER_MEMBERS: [(&str, &str); 8] = [
    ("GetArchiveExport", "ExportId"),
    ("StopArchiveExport", "ExportId"),
    ("GetArchiveSearch", "SearchId"),
    ("GetArchiveSearchResults", "SearchId"),
    ("StopArchiveSearch", "SearchId"),
    ("GetAddressListImportJob", "JobId"),
    ("StartAddressListImportJob", "JobId"),
    ("StopAddressListImportJob", "JobId"),
];

/// The member `operation` addresses its job by, or `None` for an operation that addresses no
/// job of this service — which is every other one, including the creates that MINT a job's id
/// rather than taking one.
pub(super) fn member_of(operation: &str) -> Option<&'static str> {
    JOB_IDENTIFIER_MEMBERS
        .iter()
        .find(|(served, _)| *served == operation)
        .map(|(_, member)| *member)
}
