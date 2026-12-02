// SPDX-License-Identifier: CC0-1.0

//! Amazon OpenSearch Serverless's published default-quota catalog.

use super::*;

/// One DOCUMENT-SIZE quota of this service: how large one document of a given kind may
/// be, in bytes.
///
/// Every member of such a row but the document kind's own name is the same across the
/// class — measured in bytes rather than counted, published as NOT adjustable, and worded
/// with the one sentence this service publishes for the class, which names the kind of
/// document and states the measure — so one constructor fills it and two rows of the
/// class cannot drift apart.
///
/// `subject` is the kind AS THE SENTENCE NAMES IT, article included, because neither is
/// derivable from the `QuotaName`: a policy-size row's name states the per-policy plane
/// its sentence does not, and the article is the listing's own (`an encryption policy`,
/// `a IAM Identity Center security config`). So each row states the name and the subject
/// phrase, and no row's wording is guessed from the other's.
fn document_size(code: &str, name: impl Into<String>, subject: &str, bytes: f64) -> QuotaRow {
    quota(name, bytes)
        .code(code)
        .unit("Bytes")
        .fixed()
        .describe(&format!("The maximum size of {subject} in bytes."))
}

/// One policy-DOCUMENT size quota of this service: how large one policy of a given kind
/// may be.
///
/// A policy-size row is a [`document_size`] row whose published name states the
/// per-policy plane the size is measured on and whose sentence names the kind of policy in
/// this service's own words, with the article English takes before that kind. The sentence
/// template is the one the listing states for this service's encryption-policy row; only
/// the policy kind differs between the rows.
fn policy_size(code: &str, policy_kind: &str, bytes: f64) -> QuotaRow {
    let kind = policy_kind.to_lowercase();
    let article = if kind.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    };
    document_size(
        code,
        format!("{policy_kind} policy size per policy"),
        &format!("{article} {kind} policy"),
        bytes,
    )
}

/// One DEFAULT OCU-CEILING plane of ONE collection group: the OpenSearch Compute Units a
/// collection group's workload of a given kind may scale to by default.
///
/// Every member of such a row but the workload's own name is the same across the class —
/// a capacity measured in OCUs, published as adjustable, named
/// `Default <workload> MAX Collection Group OCU setting` and worded with the one sentence
/// this service publishes for the class, which names the workload and states the
/// collection-group plane the capacity is counted on — so one constructor fills it and two
/// rows of the class cannot drift apart. The sentence is the one the recorded listing
/// states for the class's indexing and search rows; only the workload differs between
/// them.
fn collection_group_ocu_setting(code: &str, workload: &str, ocus: f64) -> QuotaRow {
    quota(
        format!("Default {workload} MAX Collection Group OCU setting"),
        ocus,
    )
    .code(code)
    .describe(&format!(
        "The default max {workload} capacity per collection group, in OpenSearch Compute \
         Units (OCUs)."
    ))
}

/// One COLLECTION plane of this service: how many collections one collection group may
/// hold on a given capacity model.
///
/// Every member of such a row but the capacity model's own name and the limit is the same
/// across the class — a plain count, published as NOT adjustable the way the classic
/// model's row is — so one constructor fills it and two rows of the class cannot drift
/// apart, and a row AWS publishes as adjustable says so itself
/// ([`QuotaRow::adjustable`]). A sentence is a row's OWN — the recorded listing names the
/// capacity model in the next-generation row's sentence and not in the classic row's — so
/// each row carries the one that listing states for it rather than one reused across the
/// class.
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
        // models this service publishes. AWS publishes the classic model's plane as NOT
        // adjustable and the next-generation one as adjustable, so a client that reads
        // adjustability to decide whether an increase can be asked for is told the truth
        // about each.
        collections_per_collection_group("L-1A85D401", "Classic", 1500.0)
            .describe("The maximum number of collections per collection group."),
        // The SAML plane of the Region. SOURCE: the recorded default-quota listing of
        // this code, which publishes it as `SAML providers per region` at 50, NOT
        // adjustable, with the sentence it carries here.
        quota("SAML providers per region", 50.0)
            .code("L-1D4405ED")
            .fixed()
            .describe("The maximum number of SAML providers per account per region."),
        collection_group_ocu_setting("L-1F7A5B5B", "search", 96.0),
        // The policy-document size planes of this service, one per kind of policy.
        // SOURCE: the recorded listing, which publishes the encryption, data-access and
        // network policy sizes under these three codes, each at 10240 bytes — the limit is
        // the row's own published fact rather than one borrowed from a sibling.
        policy_size("L-2005AF7E", "Encryption", 10240.0),
        // The DEFAULT ceiling of the indexing capacity an ACCOUNT's collections may scale
        // to, counted in OpenSearch Compute Units and published as fixed, where the
        // per-collection-group ceilings of [`collection_group_ocu_setting`] are
        // adjustable. Its sentence states the account plane the capacity is counted on,
        // which is what makes it this row's own rather than the class's.
        quota("Default indexing MAX OCU setting", 10.0)
            .code("L-50FA809B")
            .fixed()
            .describe(
                "The default indexing capacity per account, in OpenSearch Compute Units \
                 (OCUs).",
            ),
        // The IAM Identity Center SECURITY-CONFIG size plane. SOURCE: the recorded
        // listing of this code, which publishes it at 10240 bytes, as NOT adjustable and
        // not counted account-wide, with the sentence it carries here — article included,
        // since the listing words this subject with `a` rather than `an`.
        document_size(
            "L-51EC5B57",
            "IAM Identity Center security config size",
            "a IAM Identity Center security config",
            10240.0,
        ),
        // The RETENTION-policy document size: the same measured class as the policy sizes
        // above, published under its own name and limit. SOURCE: the recorded listing of
        // this code, which publishes it at 10240 bytes with the class's sentence around
        // this kind of policy.
        document_size(
            "L-7077B8EB",
            "Retention policy size",
            "a retention policy",
            10240.0,
        ),
        policy_size("L-81F90FD2", "Data access", 10240.0),
        policy_size("L-877395DB", "Network", 10240.0),
        // The POLICY-COUNT and COLLECTION-GROUP planes of the Region, both published as
        // NOT adjustable. SOURCE: the recorded listing, which states the name, the limit
        // and the sentence of each — the network-policy plane counted per account per
        // region, the collection-group plane per account.
        quota("Network policies per region", 500.0)
            .code("L-92280D4D")
            .fixed()
            .describe("The maximum number of network policies per account per region."),
        quota("Maximum collection groups", 300.0)
            .code("L-993355FF")
            .fixed()
            .describe("The maximum number of collection groups per account."),
        // The IAM Identity Center APPLICATION plane of the account, and the RETENTION
        // POLICY count below it. SOURCE: the recorded listing of these two codes, which
        // states the name, the limit and the sentence of each. Their adjustability is not
        // among the data available here, so each carries the one this service publishes
        // its COUNTED planes with — the SAML providers of a Region, its network policies
        // and its collection groups are all published as NOT adjustable — rather than a
        // flag chosen here, and each is replaced the moment its own is sourced.
        quota("IAM Identity Center applications", 1.0)
            .code("L-D5F2517B")
            .fixed()
            .describe(
                "The maximum number of IAM Identity Center applications managed by \
                 Amazon OpenSearch Serverless per account.",
            ),
        // The next-generation capacity model's collection plane. SOURCE: the recorded
        // listing, which publishes it at 10000 — the models differ in their limit, so each
        // row carries its own rather than the class's — as ADJUSTABLE, and with the
        // sentence that names the capacity model the collections belong to.
        collections_per_collection_group("L-E04A9F70", "NextGen", 10000.0)
            .adjustable()
            .describe("The maximum number of collections per NextGen collection group."),
        quota("Retention policies", 500.0)
            .code("L-F447691F")
            .fixed()
            .describe("The maximum number of retention policies per account."),
        collection_group_ocu_setting("L-FBAA6E20", "indexing", 96.0),
    ]
}
