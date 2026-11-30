// SPDX-License-Identifier: CC0-1.0

//! The hardware the EVS version catalogue PUBLISHES is the hardware the service is
//! documented to provide, over awsJson1_0.
//!
//! The rule under test: `GetVersions` publishes, for each VCF version, only the EC2
//! instance types Amazon EVS provides that version on, and for a VCF 5.2.x release or the
//! self-deployed mode that is the hardware the model's own note names — `i4i.metal`,
//! `i7i.metal-24xl` and `i7i.metal-48xl` — so a modelled `InstanceType` the note does not
//! name is published by NEITHER half of the response: no per-version `instanceTypes` entry
//! and no `instanceTypeEsxVersions` entry. The `InstanceType` enum is what a request may
//! SPELL; the catalogue is what the service OFFERS, and only the second is what the
//! discovery call reports.
//!
//! This suite judges the published catalogue against the DOCUMENTED offering, which is what
//! the sibling suites cannot do: `tests/all/provided_instance_types.rs`,
//! `tests/all/modelled_instance_type_surface.rs`, `tests/all/host_instance_type_catalogue.rs`
//! and `tests/all/versions_catalog.rs` read the published lists off the wire and hold the two
//! halves of the response — and the create paths — to each OTHER, so they own the agreement
//! and the per-version refusals, and a catalogue repopulated from every value the enum can
//! spell would still satisfy them. The catalogue reader itself is the one in
//! `tests/all/modelled_instance_type_surface.rs`. This suite judges what the discovery call
//! PUBLISHES; `tests/all/documented_hardware_host_builds.rs` is its create-path counterpart,
//! holding the hosts the two creates BUILD to the same documented offering.
//!
//! Where each clause comes from (`smithy_query(query="operation", operation="GetVersions")`,
//! `smithy_query(query="shape", shape="VcfVersionInfo,InstanceTypeEsxVersionsInfo,\
//! InstanceType,VcfVersion")` and `smithy_query(query="doc", shape="HostInfoForCreate",
//! member="instanceType")`):
//!
//! * "Returns information about VCF versions, ESX versions and EC2 instance types provided
//!   by Amazon EVS. For each VCF version, the response also includes the default ESX
//!   version and provided EC2 instance types." (`GetVersions`.)
//! * "EC2 instance types provided by Amazon EVS for this VCF version for creating
//!   environments." (`VcfVersionInfo$instanceTypes`, `@required`.)
//! * "Information about ESX versions offered for each EC2 instance type." /  "The list of
//!   ESX versions offered for this instance type." (`InstanceTypeEsxVersionsInfo`.)
//! * "With VCF 5.2.x, you can use only the `i4i.metal`, `i7i.metal-24xl`, and
//!   `i7i.metal-48xl` instance types. All of these instance types are supported with
//!   `vcfVersion` set to `SELF_DEPLOYED`." (`HostInfoForCreate$instanceType`) — the hardware
//!   the service provides, stated independently of the enum's value set.
//!
//! The rows differ along what the rule generalises over: which published VCF version is
//! judged (each one the response reports, whether it is `RESTRICTED` or `AVAILABLE`, and
//! whether Amazon EVS or the caller installs VCF), which half of the response publishes the
//! hardware, and which modelled instance type outside the documented offering is looked for.
//! A published version the note does not speak about — a release line Amazon EVS has yet to
//! publish — is the one row left to the suites that read the catalogue's own lists, and only
//! that row: every version the note does cover is judged whatever else the catalogue carries.

use std::collections::{BTreeMap, BTreeSet};

use service_com_amazonaws_evs_amazonelasticvmwareservice::ops::types as evs_types;

use crate::environment_lifecycle::{emulator, Emulator};
use crate::modelled_instance_type_surface::{
    get_versions, providing_versions, published_instance_types,
};

/// The EC2 instance types Amazon EVS is documented to provide, written out here rather than
/// read from the service, so this suite cannot drift along with the catalogue it checks.
///
/// Source: the `HostInfoForCreate$instanceType` note (`smithy_query(query="doc",
/// shape="HostInfoForCreate", member="instanceType")`) — "With VCF 5.2.x, you can use only
/// the `i4i.metal`, `i7i.metal-24xl`, and `i7i.metal-48xl` instance types. All of these
/// instance types are supported with `vcfVersion` set to `SELF_DEPLOYED`."
pub(crate) const DOCUMENTED_INSTANCE_TYPES: [&str; 3] =
    ["i4i.metal", "i7i.metal-24xl", "i7i.metal-48xl"];

/// The prefix of a `VcfVersion` value naming a VCF 5.2.x release, the releases the note
/// above speaks about (`smithy_query(query="shape", shape="VcfVersion")` reports `VCF-5.2.1`
/// and `VCF-5.2.2` beside [`SELF_DEPLOYED`]).
const VCF_5_2_PREFIX: &str = "VCF-5.2.";

/// The `VcfVersion` value naming the mode in which the CALLER installs VCF, the second half
/// of the note above ("All of these instance types are supported with `vcfVersion` set to
/// `SELF_DEPLOYED`").
pub(crate) const SELF_DEPLOYED: &str = "SELF_DEPLOYED";

/// Whether the documented offering speaks about `vcf_version`: a VCF 5.2.x release, or the
/// self-deployed mode. A version outside both is one the note says nothing about, so it is
/// no row of this suite.
pub(crate) fn is_documented_version(vcf_version: &str) -> bool {
    vcf_version.starts_with(VCF_5_2_PREFIX) || vcf_version == SELF_DEPLOYED
}

/// The modelled `InstanceType` values the documented offering does NOT name: hardware the
/// API can spell and the service does not provide, which is what the rows below look for in
/// the published catalogue. Read from the enum this crate generates FROM the model, so a
/// model that gains a value gains a row.
pub(crate) fn undocumented_modelled_types() -> Vec<&'static str> {
    evs_types::INSTANCE_TYPE_VALUES
        .iter()
        .copied()
        .filter(|instance_type| !DOCUMENTED_INSTANCE_TYPES.contains(instance_type))
        .collect()
}

/// `VCF version -> the EC2 instance types the catalogue publishes it as provided on`, read
/// from the wire through the sibling suite's catalogue reader.
async fn offered_hardware(router: &Emulator) -> (BTreeMap<String, BTreeSet<String>>, Vec<String>) {
    let body = get_versions(router).await;
    let mut per_version: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (instance_type, versions) in providing_versions(&body) {
        for vcf_version in versions {
            per_version
                .entry(vcf_version)
                .or_default()
                .insert(instance_type.clone());
        }
    }
    assert!(
        !per_version.is_empty(),
        "case \"the published catalogue\": Amazon EVS provides at least one VCF version on at \
         least one instance type, got {body}"
    );
    (per_version, published_instance_types(&body))
}

#[test]
fn the_documented_hardware_is_spelled_by_the_modelled_instance_type_enum() {
    let modelled: BTreeSet<&str> = evs_types::INSTANCE_TYPE_VALUES.iter().copied().collect();
    let documented: BTreeSet<&str> = DOCUMENTED_INSTANCE_TYPES.iter().copied().collect();
    assert!(
        documented.is_subset(&modelled),
        "case \"the documented hardware\": every documented instance type must be a declared \
         InstanceType {modelled:?}, got {documented:?}"
    );
}

#[tokio::test]
async fn every_published_version_is_offered_only_on_the_documented_hardware() {
    let router = emulator();
    let (per_version, _) = offered_hardware(&router).await;
    let documented: BTreeSet<&str> = DOCUMENTED_INSTANCE_TYPES.iter().copied().collect();

    // One row per published VCF version: the note says a VCF 5.2.x release can use ONLY the
    // documented types, so a published list is a subset of them, and that all of them are
    // supported in the self-deployed mode, so that row carries every one. A version the note
    // does not speak about is skipped — and only it.
    for (vcf_version, published) in &per_version {
        if !is_documented_version(vcf_version) {
            continue;
        }
        let published: BTreeSet<&str> = published.iter().map(String::as_str).collect();
        assert!(
            published.is_subset(&documented),
            "case {vcf_version:?}: only the documented hardware {documented:?} may be offered, \
             got {published:?}"
        );
        if vcf_version == SELF_DEPLOYED {
            assert!(
                documented.is_subset(&published),
                "case {vcf_version:?}: every documented instance type is supported in the \
                 self-deployed mode, expected {documented:?}, got {published:?}"
            );
        }
    }
}

#[tokio::test]
async fn hardware_outside_the_documented_offering_is_published_by_neither_half() {
    let router = emulator();
    let (per_version, reported) = offered_hardware(&router).await;

    // One row per modelled instance type the note does not name. The per-version half: no
    // version the note speaks about may be offered on it.
    for instance_type in undocumented_modelled_types() {
        let offered_on: Vec<&str> = per_version
            .iter()
            .filter(|(vcf_version, published)| {
                is_documented_version(vcf_version) && published.contains(instance_type)
            })
            .map(|(vcf_version, _)| vcf_version.as_str())
            .collect();
        assert!(
            offered_on.is_empty(),
            "case {instance_type:?}: hardware the service does not provide must be published \
             for no version the documented offering covers, got {offered_on:?}"
        );

        // And the ESX-version half: a type no such version is offered on carries no
        // `instanceTypeEsxVersions` entry either, since the builds of an entry are offered ON
        // that hardware. A version outside the note's scope could provide it, so the row is
        // judged against the versions that actually do.
        if reported.iter().any(|listed| listed == instance_type) {
            let provided_by: Vec<&str> = per_version
                .iter()
                .filter(|(_, published)| published.contains(instance_type))
                .map(|(vcf_version, _)| vcf_version.as_str())
                .collect();
            assert!(
                !provided_by.is_empty(),
                "case {instance_type:?}: ESX versions may be offered only for hardware some \
                 published VCF version provides, got the entry with the providing versions \
                 {provided_by:?} and the reported hardware {reported:?}"
            );
        }
    }
}
