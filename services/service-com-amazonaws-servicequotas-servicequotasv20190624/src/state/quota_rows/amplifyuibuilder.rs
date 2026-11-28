// SPDX-License-Identifier: CC0-1.0

//! Amplify UI Builder's published default-quota catalog.

use super::*;

/// One document-SIZE quota of this service: how large one document of a given kind may
/// be.
///
/// Every member of such a row but the document kind's own name is the same across the
/// class — measured in kilobytes rather than counted, published as NOT adjustable, and
/// worded with the one sentence this service publishes for the class, which names the
/// kind of document and states the measure — so one constructor fills it and two rows of
/// the class cannot drift apart. The sentence template is the one the recorded listing
/// states for this service's theme-size and form-size rows; only the document kind
/// differs between the rows.
fn document_size(code: &str, document_kind: &str, kilobytes: f64) -> QuotaRow {
    quota(format!("{document_kind} size"), kilobytes)
        .code(code)
        .unit("Kilobytes")
        .fixed()
        .describe(&format!(
            "The maximum size (in KB) of the {}.",
            document_kind.to_lowercase()
        ))
}

/// One per-APP document plane of this service: how many documents of a given kind one
/// Amplify app may hold.
///
/// As with [`document_size`], the class differs only in the kind of document it counts:
/// every row is a plain count, published as NOT adjustable, and worded with the one
/// sentence this service publishes for the class. The sentence template is the one the
/// recorded listing states for this service's views-per-app row.
fn documents_per_app(code: &str, document_kind_plural: &str, documents: f64) -> QuotaRow {
    quota(format!("{document_kind_plural} per app"), documents)
        .code(code)
        .fixed()
        .describe(&format!(
            "The maximum number of {} that you can create per Amplify app in the current \
             Region.",
            document_kind_plural.to_lowercase()
        ))
}

/// Amplify UI Builder's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `amplifyuibuilder` service code,
/// which states which quota each `QuotaCode` names and the facts published under it: a
/// size plane and a per-app count plane for each of the four kinds of document this
/// service stores, every one of them published as not adjustable, each size plane at 350
/// kilobytes and each per-app plane at 1000 — the limit is the fact that listing states
/// for the row's own code rather than one carried over from a class sibling.
///
/// Every row is published under the `L-` code AWS mints for it, in code order.
pub(in crate::state) fn amplifyuibuilder_quotas() -> Vec<QuotaRow> {
    vec![
        documents_per_app("L-429DD3BA", "Themes", 1000.0),
        document_size("L-4FE3AB63", "Component", 350.0),
        document_size("L-A25B72F2", "Form", 350.0),
        document_size("L-CA57203B", "View", 350.0),
        document_size("L-D500C0BA", "Theme", 350.0),
        documents_per_app("L-E4AD9560", "Views", 1000.0),
        documents_per_app("L-E5E3CF14", "Components", 1000.0),
        documents_per_app("L-F527F6EB", "Forms", 1000.0),
    ]
}
