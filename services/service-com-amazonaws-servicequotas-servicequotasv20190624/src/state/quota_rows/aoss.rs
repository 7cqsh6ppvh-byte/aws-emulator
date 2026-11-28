// SPDX-License-Identifier: CC0-1.0

//! Amazon OpenSearch Serverless's published default-quota catalog.

use super::*;

/// One policy-DOCUMENT size quota of this service: how large one policy of a given kind
/// may be.
///
/// Every member of such a row but the policy kind's own name is the same across the
/// class — measured in bytes rather than counted, published as NOT adjustable, and worded
/// with the one sentence this service publishes for the class, which names the kind of
/// policy and states the measure — so one constructor fills it and two rows of the class
/// cannot drift apart. The sentence template is the one the listing states for this
/// service's encryption-policy row; only the policy kind differs between the rows.
fn policy_size(code: &str, policy_kind: &str, bytes: f64) -> QuotaRow {
    let kind = policy_kind.to_lowercase();
    let article = if kind.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    };
    quota(format!("{policy_kind} policy size per policy"), bytes)
        .code(code)
        .unit("Bytes")
        .fixed()
        .describe(&format!(
            "The maximum size of {article} {kind} policy in bytes."
        ))
}

/// One COLLECTION plane of this service: how many collections one collection group may
/// hold on a given capacity model.
///
/// Every member of such a row but the capacity model's own name and the limit is the same
/// across the class — a plain count, published as NOT adjustable because the capacity
/// model fixes it — so one constructor fills it and two rows of the class cannot drift
/// apart. A sentence is a row's OWN, so the one the recorded listing states for the
/// classic model's row is published on that row rather than reused across the class.
fn collections_per_collection_group(
    code: &str,
    capacity_model: &str,
    collections: f64,
) -> QuotaRow {
    quota(
        format!("Collections per Collection Group ({capacity_model})"),
        collections,
    )
    .code(code)
    .fixed()
}

/// Amazon OpenSearch Serverless's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `aoss` service code, which states
/// which quota each `QuotaCode` names and the facts published under it.
///
/// Every row is published under the `L-` code AWS mints for it, in code order. The other
/// quotas that listing carries — the ones under a code whose published name and value no
/// source available here states — are left to the default-quota-set gap rather than
/// published under a guessed fact, the way [`super::access_analyzer_quotas`] leaves the
/// rest of that service's catalog.
pub(in crate::state) fn aoss_quotas() -> Vec<QuotaRow> {
    vec![
        // The collection plane of ONE collection group, on each of the two capacity
        // models this service publishes. AWS publishes both as NOT adjustable: the
        // capacity model fixes them, so a client that reads adjustability to decide
        // whether an increase can be asked for is told the truth about them.
        collections_per_collection_group("L-1A85D401", "Classic", 1500.0)
            .describe("The maximum number of collections per collection group."),
        // The SAML plane of the Region. SOURCE: the recorded default-quota listing of
        // this code, which publishes it as `SAML providers per region` at 50 and NOT
        // adjustable. The sentence it words the row with is withheld, so the row
        // publishes no description rather than wording of this catalog's own.
        quota("SAML providers per region", 50.0)
            .code("L-1D4405ED")
            .fixed(),
        // The policy-document size planes of this service, one per kind of policy.
        // SOURCE: the recorded listing, which publishes the encryption, data-access and
        // network policy sizes under these three codes, each at 10240 bytes — the limit is
        // the row's own published fact rather than one borrowed from a sibling.
        policy_size("L-2005AF7E", "Encryption", 10240.0),
        // The DEFAULT ceiling of the indexing capacity an account's collections may scale
        // to, counted in OpenSearch Compute Units: AWS publishes the account-wide setting
        // as fixed and the per-collection-group one as adjustable. No sentence of this
        // class is among the data available here — neither row of it is sourced — so
        // neither publishes one rather than wording of this catalog's own.
        quota("Default indexing MAX OCU setting", 10.0)
            .code("L-50FA809B")
            .fixed(),
        policy_size("L-81F90FD2", "Data access", 10240.0),
        policy_size("L-877395DB", "Network", 10240.0),
        // The next-generation capacity model's collection plane. SOURCE: the recorded
        // listing, which publishes it at 10000 — the models differ in their limit, so each
        // row carries its own rather than the class's. The sentence that listing states
        // for it is withheld, so it publishes none rather than the classic row's sentence
        // or wording of this catalog's own.
        collections_per_collection_group("L-E04A9F70", "NextGen", 10000.0),
        quota("Default indexing MAX Collection Group OCU setting", 96.0).code("L-FBAA6E20"),
    ]
}
