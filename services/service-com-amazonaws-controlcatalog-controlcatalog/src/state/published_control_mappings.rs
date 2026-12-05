// SPDX-License-Identifier: CC0-1.0

//! The control mappings the Control Catalog publishes, as data: one entry per control,
//! carrying that control's published mapping rows in the order the catalog publishes
//! them.
//!
//! ## Why a control's mapping set is content rather than a derivation
//!
//! `ListControlMappings` "[r]eturns a paginated list of control mappings from the Control
//! Catalog", each row carrying the control's ARN, a `MappingType` and the matching
//! `Mapping` union member
//! (`smithy_query(query="operation", operation="ListControlMappings",
//! model_path="services/service-com-amazonaws-controlcatalog-controlcatalog/smithy-model/com-amazonaws-controlcatalog-controlcatalog.json")`).
//! Which rows a control has — which compliance-framework requirement, under which
//! framework designator, and which common control — is a fact the catalog PUBLISHES about
//! that control, exactly as its name and its description are: it is not a function of the
//! control's row, of the objective the control implements or of anything in the request,
//! and the catalog is account- and Region-independent, so one control ARN carries one
//! mapping set for every caller and on every run. So a control whose published rows this
//! crate records is served from them, in the order they are published, rather than from
//! the cross-walk of the objective it implements.
//!
//! A control this table does not name keeps that cross-walk
//! (`super::published_controls::framework_mappings`, plus the common control its row says
//! it implements), which is all a control whose published mapping set is not recorded here
//! can be served under. The relations between two published controls are recorded with the
//! pair they hold between (`super::published_controls::RELATED_CONTROLS`) rather than per
//! control, because a relation is reported from both sides; a control's RELATED_CONTROL
//! rows therefore come from there whether or not this table names it.
//!
//! ## Where the values come from
//!
//! Source: the Control Catalog's own published control-mapping table — the rows
//! `ListControlMappings` returns for the control. A FRAMEWORK row names a published
//! framework by the designator the catalog publishes it under, paired with that
//! framework's own identifier for the requirement (the designators are the ones
//! `super::published_controls` declares); a COMMON_CONTROL row names the common control
//! the control implements, written here as that entry's slug in
//! `super::published_ontology` so the row is served under the ARN the catalog serves that
//! entry under and resolves through `ListCommonControls`.
//!
//! An entry carries the published rows this crate HOLDS for its control, which for a
//! control the catalog publishes many rows for is part of that control's published set:
//! a row this crate does not hold is left out rather than minted, because a
//! framework/item pair the catalog never published for a control is invented evidence in
//! a compliance report. For the same reason a row naming a common control or a control
//! this catalog does not publish is left out: the mapping set stays referentially closed,
//! so every row resolves through the operation that owns what it names.
//!
//! Each row below is one the catalog's own answer for that control carries. Where that
//! answer also fixes the row's PLACE in the set, the row is recorded in that place, so a
//! client reading the set in order reads it in the order the catalog publishes it. A row
//! whose place this crate does not hold takes the first place the publication leaves
//! free, and a place held by a published row this crate cannot name — one naming a common
//! control or a control the catalog does not publish — counts as free, because nothing
//! can be served there: so the rows after such a place close up, and the set is the
//! published sequence with the rows this crate cannot serve removed rather than a
//! resequencing of it.

use super::published_controls::{
    FrameworkItem, ACSC_ISM_02_MAR_2023, AWS_WAF_V10, CCCS_MEDIUM_CLOUD_CONTROL_MAY_2019,
    CIS_CONTROLS_V7_1, CIS_CONTROLS_V8_0, CMMC_LEVEL_2, CRI_PROFILE_V2_2, FEDRAMP_R4, FEDRAMP_R5,
    ISO_IEC_27001_2013_ANNEX_A, ISO_IEC_27001_2022_ANNEX_A, NIST_CSF_V1_1, NIST_SP_800_53_R5,
    NIST_SP_800_171_R2, PCI_DSS_V3_2_1, PCI_DSS_V4_0,
};

/// One row of a control's published mapping set.
///
/// The variant names the `Mapping` union member the row carries, which is also what names
/// its `MappingType` (see [`super::MappingDetails::mapping_type`]), so a recorded row
/// cannot be published under a type its details do not match.
#[derive(Debug)]
pub(super) enum PublishedMapping {
    /// A published compliance-framework requirement the control satisfies:
    /// `(the framework's designator, that framework's own identifier for it)`.
    Framework(FrameworkItem),
    /// A common control the control implements, by its slug in
    /// [`super::published_ontology`].
    CommonControl(&'static str),
}

/// One control's published mapping set: the `slug` of its row in
/// [`super::published_controls`], and its rows in the order the catalog publishes them.
#[derive(Debug)]
pub(super) struct PublishedMappingSet {
    pub(super) slug: &'static str,
    pub(super) mappings: &'static [PublishedMapping],
}

/// The published mapping set of every control this crate records one for.
///
/// A `[n]` in a row's comment is the place the publication gives that row in the
/// control's set; a row with no such mark is one of the set whose place this crate does
/// not hold, and it takes the first place the publication leaves free (see the module
/// header).
pub(super) const PUBLISHED_CONTROL_MAPPINGS: &[PublishedMappingSet] = &[
    // The control over advanced security on an Amazon Cognito user pool: the catalog
    // publishes it against the authentication-strength requirements of the frameworks it
    // cross-walks into, at each edition it publishes those frameworks at — the two
    // FedRAMP baselines, the two PCI DSS editions, the 2013 Annex A numbering of
    // ISO/IEC 27001 and the dated CCCS cloud-control profile.
    PublishedMappingSet {
        slug: "cognito-user-pool-advanced-security-enabled",
        mappings: &[
            // [0] "Access permissions and authorizations are managed".
            PublishedMapping::Framework((NIST_CSF_V1_1, "PR.AC-4")),
            // [1] "Rely on a centralized identity provider".
            PublishedMapping::Framework((AWS_WAF_V10, "SEC08-BP04")),
            // [2] "Require multi-factor authentication".
            PublishedMapping::Framework((CIS_CONTROLS_V7_1, "16.3")),
            // [3] "Strong authentication for users and administrators is established and
            // managed".
            PublishedMapping::Framework((PCI_DSS_V4_0, "8.2.1")),
            // [4] The same requirement at the edition before it, which numbered it 8.6.
            PublishedMapping::Framework((PCI_DSS_V3_2_1, "8.6")),
            // [5], [6] "Session termination", in the revision-4 baseline and in the
            // dated CCCS profile — two publications composed of the same control
            // catalogue, each naming the control by its own identifier for it.
            PublishedMapping::Framework((FEDRAMP_R4, "AC-12")),
            PublishedMapping::Framework((CCCS_MEDIUM_CLOUD_CONTROL_MAY_2019, "AC-12")),
            // "Access enforcement", in the revision-4 baseline.
            PublishedMapping::Framework((FEDRAMP_R4, "AC-3")),
            // [8] "Information access restriction", in the 2013 Annex A numbering.
            PublishedMapping::Framework((ISO_IEC_27001_2013_ANNEX_A, "A.9.4.1")),
            // [9] "Limit system access to the types of transactions and functions
            // authorized users are permitted to execute".
            PublishedMapping::Framework((NIST_SP_800_171_R2, "3.1.2")),
            // [10] "Protect information through access control lists".
            PublishedMapping::Framework((CIS_CONTROLS_V7_1, "14.6")),
            // [11] "Access enforcement", in the dated CCCS profile.
            PublishedMapping::Framework((CCCS_MEDIUM_CLOUD_CONTROL_MAY_2019, "AC-3")),
            // [12] "Multi-factor authentication is implemented".
            PublishedMapping::Framework((PCI_DSS_V4_0, "8.3.3")),
            // [13] "Session termination", in the revision-5 baseline.
            PublishedMapping::Framework((FEDRAMP_R5, "AC-12")),
            // The common control the control implements.
            PublishedMapping::CommonControl("intrusion-detection-deployment"),
        ],
    },
    // The Security Hub-implemented control over public access to a Redshift Serverless
    // workgroup: the catalog publishes it against the network-boundary and data-protection
    // requirements, the COMMON_CONTROL row among the framework rows rather than after
    // them.
    PublishedMappingSet {
        slug: "securityhub-redshift-serverless-3",
        mappings: &[
            // [0] "Network segmentation is implemented".
            PublishedMapping::Framework((CRI_PROFILE_V2_2, "PR.IR-01.03")),
            // [1] "Access to assets is authorized".
            PublishedMapping::Framework((CRI_PROFILE_V2_2, "PR.AA-03.02")),
            // [2] "Security of network services".
            PublishedMapping::Framework((ISO_IEC_27001_2022_ANNEX_A, "8.22")),
            // [3] "Boundary protection".
            PublishedMapping::Framework((NIST_SP_800_53_R5, "SC-7")),
            // "Configure data access control lists".
            PublishedMapping::Framework((CIS_CONTROLS_V8_0, "3.3")),
            // [5] The common control the control implements.
            PublishedMapping::CommonControl("restrict-public-access"),
            // [6], [7] "Data at rest is protected" and "Data is protected in transit".
            PublishedMapping::Framework((CRI_PROFILE_V2_2, "PR.DS-01.02")),
            PublishedMapping::Framework((CRI_PROFILE_V2_2, "PR.DS-01.01")),
            // [8] "Boundary protection | access points", a control enhancement of the
            // boundary-protection control, numbered as the publication numbers its
            // enhancements.
            PublishedMapping::Framework((NIST_SP_800_53_R5, "SC-7(3)")),
            // [9] "Control traffic at all network layers".
            PublishedMapping::Framework((AWS_WAF_V10, "SEC05-BP02")),
            // [10] "Control the flow of CUI in accordance with approved authorizations".
            PublishedMapping::Framework((CMMC_LEVEL_2, "AC.L2-3.1.3")),
            // [11] "Network segmentation", in the dated ISM profile.
            PublishedMapping::Framework((ACSC_ISM_02_MAR_2023, "ISM-1182")),
        ],
    },
    // The control over detailed monitoring of an EC2 instance: the catalog publishes it
    // against the monitoring and event-detection requirements. Its published set also
    // carries a COMMON_CONTROL row ([1]) naming a common control, and a RELATED_CONTROL
    // row ([3]) naming a control, that this catalog does not publish; both are left out
    // rather than pointed at nothing. The rows whose place this crate does not hold take
    // those two places, so the set runs one place short of the publication once they are
    // used up — the row published at [8] is the eighth row served.
    PublishedMappingSet {
        slug: "ec2-instance-detailed-monitoring-enabled",
        mappings: &[
            // [0] "Networks and network services are monitored".
            PublishedMapping::Framework((CRI_PROFILE_V2_2, "PR.IR-04.01")),
            // "Monitoring activities".
            PublishedMapping::Framework((ISO_IEC_27001_2022_ANNEX_A, "8.9")),
            // [2] "Audit logs are reviewed".
            PublishedMapping::Framework((PCI_DSS_V4_0, "10.4.2")),
            // "Computing resources are monitored".
            PublishedMapping::Framework((CRI_PROFILE_V2_2, "PR.PS-04.02")),
            // "Adverse events are analysed".
            PublishedMapping::Framework((CRI_PROFILE_V2_2, "DE.AE-03.01")),
            // The common control the control's own row names as the one it implements.
            PublishedMapping::CommonControl("asset-performance-management"),
            // [6] "Logging".
            PublishedMapping::Framework((ISO_IEC_27001_2022_ANNEX_A, "8.15")),
            // [8] "Monitoring activities", the clause after it.
            PublishedMapping::Framework((ISO_IEC_27001_2022_ANNEX_A, "8.16")),
        ],
    },
];

/// The published mapping rows the catalog records for the control `slug` names, or `None`
/// when this crate records none for it — in which case the control reports the cross-walk
/// of the objective it implements.
pub(super) fn published_mappings(slug: &str) -> Option<&'static [PublishedMapping]> {
    PUBLISHED_CONTROL_MAPPINGS
        .iter()
        .find(|set| set.slug == slug)
        .map(|set| set.mappings)
}

/// Does every recorded mapping set name a control the catalog publishes?
///
/// A renamed slug would otherwise leave its control served from the objective cross-walk
/// with no signal, which is the defect this table exists to close.
pub(super) fn every_recorded_set_names_a_published_control() -> bool {
    PUBLISHED_CONTROL_MAPPINGS.iter().all(|set| {
        super::published_controls::published_controls().any(|control| control.slug == set.slug)
    })
}
