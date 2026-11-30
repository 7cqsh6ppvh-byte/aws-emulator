// SPDX-License-Identifier: CC0-1.0

//! A host is BUILT only on the EC2 hardware Amazon EVS is documented to provide for its
//! environment's VCF version, over awsJson1_0.
//!
//! The rule under test: the `instanceType` a `HostInfoForCreate` asks a host for is one of
//! the EC2 instance types Amazon EVS provides for that environment's VCF version, and for a
//! VCF 5.2.x release that is only the hardware the member's own note names — `i4i.metal`,
//! `i7i.metal-24xl` and `i7i.metal-48xl` — so a request asking for a modelled
//! `InstanceType` outside it is refused with the aggregated `ValidationException` naming the
//! member that asked for it and stores nothing, whichever of the two operations that take a
//! `HostInfoForCreate` carried it.
//!
//! This suite judges the APPLIED restriction against the DOCUMENTED offering, which the
//! sibling suites cannot do: `tests/all/host_instance_type_catalogue.rs` and
//! `tests/all/provided_instance_types.rs` read every row's verdict off the WIRE catalogue, so
//! they hold the create paths to whatever that catalogue happens to publish and a catalogue
//! repopulated from every value the `InstanceType` enum can spell would still satisfy them;
//! `tests/all/documented_provided_hardware.rs` holds the PUBLISHED catalogue to the note but
//! calls neither create. The hardware the note names is written out here rather than read
//! from the service, so this suite cannot drift along with the catalogue it checks.
//!
//! Where each clause comes from (`smithy_query(query="doc", shape="HostInfoForCreate",
//! member="instanceType")`, `smithy_query(query="shape",
//! shape="VcfVersionInfo,HostInfoForCreate,HostInfoForCreateList,InstanceType,VcfVersion")`
//! and `smithy_query(query="operation",
//! operation="CreateEnvironmentHost,CreateEnvironment")`):
//!
//! * "With VCF 5.2.x, you can use only the `i4i.metal`, `i7i.metal-24xl`, and
//!   `i7i.metal-48xl` instance types. All of these instance types are supported with
//!   `vcfVersion` set to `SELF_DEPLOYED`." (`HostInfoForCreate$instanceType`) — the hardware
//!   a host of such a version can be built on, stated independently of the enum's value set.
//! * "EC2 instance types provided by Amazon EVS for this VCF version for creating
//!   environments." (`VcfVersionInfo$instanceTypes`, `@required`) — the same fact, per
//!   version, as the discovery call publishes it.
//! * `ValidationException` (HTTP 400) is the only client-input error either create models,
//!   and it carries a `fieldList`, so a refused member is named there.
//! * "no hosts are added and no VCF installation is performed" for `SELF_DEPLOYED`
//!   (`CreateEnvironment`) — a create that builds no host names no hardware, so its `hosts`
//!   entries are inert and the `CreateEnvironment` rows below are the versions Amazon EVS
//!   installs.
//!
//! The rows differ along what the rule generalises over: which VCF version the environment
//! runs (each one the discovery call reports that the note speaks about, `RESTRICTED` or
//! `AVAILABLE`), which modelled instance type outside the documented offering is asked for,
//! which operation asks for it, and — for the create that carries a list — which entries of
//! one request ask for it and how many.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use service_com_amazonaws_evs_amazonelasticvmwareservice::ops::types as evs_types;
use service_com_amazonaws_evs_amazonelasticvmwareservice::state as evs;

use crate::documented_provided_hardware::{
    is_documented_version, undocumented_modelled_types, DOCUMENTED_INSTANCE_TYPES,
};
use crate::environment_lifecycle::{
    call, emulator, error_type, settle, vlans_with_prefix, Emulator, HOST_KEY_PAIR_NAME,
};
use crate::host_instance_type_catalogue::{
    deployed_environment, listed_instance_types, message_for, named_members, published_catalogue,
    slug, HOSTS_LENGTH,
};

/// The documented hardware `vcf_version` is also PUBLISHED on, so a row that wants a host
/// SERVED has a type to ask for: the catalogue may narrow a version further than the note
/// does (a `RESTRICTED` release offered on part of the hardware), and it may not widen it.
fn documented_type_provided_for(provided: &[String]) -> Option<&'static str> {
    DOCUMENTED_INSTANCE_TYPES
        .into_iter()
        .find(|documented| provided.iter().any(|listed| listed == documented))
}

/// The VCF versions the discovery call reports that the note speaks about, each with the
/// hardware it publishes and one documented type it publishes — the rows of this suite.
async fn documented_versions(router: &Emulator) -> Vec<(String, Vec<String>, &'static str)> {
    let rows: Vec<(String, Vec<String>, &'static str)> = published_catalogue(router)
        .await
        .into_iter()
        .filter(|(vcf_version, _)| is_documented_version(vcf_version))
        .map(|(vcf_version, provided)| {
            let served = documented_type_provided_for(&provided).unwrap_or_else(|| {
                panic!(
                    "case {vcf_version:?}: a published VCF version is provided on at least one \
                     of the documented instance types {DOCUMENTED_INSTANCE_TYPES:?}, got \
                     {provided:?}"
                )
            });
            (vcf_version, provided, served)
        })
        .collect();
    assert!(
        !rows.is_empty(),
        "case \"the published catalogue\": Amazon EVS publishes at least one VCF version the \
         documented offering speaks about"
    );
    rows
}

#[test]
fn the_rows_are_the_modelled_hardware_the_documented_offering_leaves_out() {
    let modelled: BTreeSet<&str> = evs_types::INSTANCE_TYPE_VALUES.iter().copied().collect();
    let documented: BTreeSet<&str> = DOCUMENTED_INSTANCE_TYPES.into_iter().collect();
    let rows: BTreeSet<&str> = undocumented_modelled_types().into_iter().collect();
    let expected: BTreeSet<&str> = modelled.difference(&documented).copied().collect();
    assert_eq!(
        rows, expected,
        "case \"the modelled hardware outside the documented offering\": expected \
         {expected:?}, got {rows:?}"
    );
}

#[tokio::test]
async fn create_environment_host_refuses_hardware_outside_the_documented_offering() {
    let router = emulator();
    let rows = documented_versions(&router).await;
    let undocumented = undocumented_modelled_types();
    // A model whose every value the note names leaves this half of the rule nothing to
    // refuse, exactly as the sibling suites treat a catalogue that provides every type.
    if undocumented.is_empty() {
        return;
    }

    // One environment per published VCF version the note speaks about, and in each: one
    // request per modelled instance type the note leaves out, then one for a documented type
    // that version is published on — so the refusals are the hardware's and not the
    // environment's.
    for (index, (vcf_version, provided, served)) in rows.iter().enumerate() {
        let environment = deployed_environment(
            &router,
            vcf_version,
            vcf_version,
            &format!("documented-hardware-{index}"),
        )
        .await;

        for (ordinal, instance_type) in undocumented.iter().enumerate() {
            let case = format!("{vcf_version} on {instance_type}");
            let request = json!({
                "environmentId": environment,
                "host": {
                    "hostName": format!("esx-doc-{index}-{ordinal}-{}", slug(instance_type)),
                    "keyName": HOST_KEY_PAIR_NAME,
                    "instanceType": instance_type,
                },
            });
            let (status, answer) = call(&router, "CreateEnvironmentHost", &request).await;
            assert_eq!(
                status, 400,
                "case {case:?}: hardware the documented offering leaves out must be refused \
                 for a version it speaks about, got {status} ({}) {answer}",
                error_type(&answer)
            );
            assert_eq!(
                error_type(&answer),
                "ValidationException",
                "case {case:?}: expected a ValidationException, got {answer}"
            );
            assert_eq!(
                named_members(&answer),
                vec!["host.instanceType".to_string()],
                "case {case:?}: the refusal must name the member that asked for the instance \
                 type, got {answer}"
            );
            let message = message_for(&answer, "host.instanceType").unwrap_or_default();
            for expected in std::iter::once((*instance_type).to_string())
                .chain(std::iter::once(vcf_version.clone()))
                .chain(provided.iter().cloned())
            {
                assert!(
                    message.contains(&expected),
                    "case {case:?}: the sentence must name {expected:?} — the type asked for, \
                     the VCF version it was asked for and the types that are provided for it — \
                     got {message:?}"
                );
            }
        }

        // And the documented hardware that version IS published on builds a host, so the
        // refusals above are the note's restriction and not a blanket one.
        let host_name = format!("esx-doc-{index}-served");
        let request = json!({
            "environmentId": environment,
            "host": {
                "hostName": host_name,
                "keyName": HOST_KEY_PAIR_NAME,
                "instanceType": served,
            },
        });
        let case = format!("{vcf_version} on {served}");
        let (status, answer) = call(&router, "CreateEnvironmentHost", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: documented hardware the catalogue publishes for this version must \
             be accepted, got {status} ({}) {answer}",
            error_type(&answer)
        );
        let reported = answer["host"]["instanceType"].as_str().unwrap_or("<none>");
        assert_eq!(
            reported, *served,
            "case {case:?}: the host must report the hardware it was built on, got {reported:?}"
        );

        // A refused request stores nothing, so the environment holds exactly the one host
        // that was served.
        let listed = listed_instance_types(&router, vcf_version, &environment).await;
        let expected: BTreeSet<String> = std::iter::once((*served).to_string()).collect();
        assert_eq!(
            listed, expected,
            "case {vcf_version:?}: the environment must hold the host built on documented \
             hardware and no other, expected {expected:?}, got {listed:?}"
        );
    }
}

#[tokio::test]
async fn create_environment_refuses_every_hosts_entry_outside_the_documented_offering() {
    let router = emulator();
    let rows = documented_versions(&router).await;
    let undocumented = undocumented_modelled_types();
    if undocumented.is_empty() {
        return;
    }

    // Per published VCF version the note speaks about and Amazon EVS INSTALLS: the creates
    // that differ in which entries ask for hardware the note leaves out and how many — one
    // entry in the middle of the list, every entry, and none at all.
    for (index, (vcf_version, _, served)) in rows.iter().enumerate() {
        if !evs::installs_vcf(vcf_version) {
            continue;
        }
        let one_entry: Vec<&str> = (0..HOSTS_LENGTH)
            .map(|ordinal| {
                if ordinal == HOSTS_LENGTH / 2 {
                    undocumented[0]
                } else {
                    *served
                }
            })
            .collect();
        let every_entry: Vec<&str> = (0..HOSTS_LENGTH)
            .map(|ordinal| undocumented[ordinal % undocumented.len()])
            .collect();
        let no_entry: Vec<&str> = (0..HOSTS_LENGTH).map(|_| *served).collect();

        for (chunk, asked_for) in [one_entry, every_entry, no_entry].into_iter().enumerate() {
            let case = format!("a create of {vcf_version} carrying the hosts {asked_for:?}");
            let hosts: Vec<Value> = asked_for
                .iter()
                .enumerate()
                .map(|(ordinal, instance_type)| {
                    json!({
                        "hostName": format!(
                            "req-doc-{index}-{chunk}-{ordinal}-{}",
                            slug(instance_type),
                        ),
                        "keyName": HOST_KEY_PAIR_NAME,
                        "instanceType": instance_type,
                    })
                })
                .collect();
            let expected_members: Vec<String> = asked_for
                .iter()
                .enumerate()
                .filter(|(_, instance_type)| {
                    !DOCUMENTED_INSTANCE_TYPES.contains(*instance_type)
                })
                .map(|(ordinal, _)| format!("hosts[{ordinal}].instanceType"))
                .collect();

            let (vpc_id, subnet_id) = router.fresh_network();
            let environment_name = format!("documented-entries-{index}-{chunk}");
            let request = json!({
                "vpcId": vpc_id,
                "serviceAccessSubnetId": subnet_id,
                "vcfVersion": vcf_version,
                "termsAccepted": true,
                "environmentName": environment_name,
                "initialVlans": vlans_with_prefix(24),
                "hosts": hosts,
            });
            let (status, body) = call(&router, "CreateEnvironment", &request).await;

            if expected_members.is_empty() {
                assert_eq!(
                    status, 200,
                    "case {case:?}: every entry asks for documented hardware this version is \
                     published on, got {status} ({}) {body}",
                    error_type(&body)
                );
                let environment = body["environment"]["environmentId"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: no environmentId in {body}"))
                    .to_string();
                settle(&router);
                let listed = listed_instance_types(&router, &case, &environment).await;
                let expected: BTreeSet<String> =
                    asked_for.iter().map(|value| (*value).to_string()).collect();
                assert_eq!(
                    listed, expected,
                    "case {case:?}: expected the hosts {expected:?}, got {listed:?}"
                );
                continue;
            }

            assert_eq!(
                status, 400,
                "case {case:?}: an entry asking for hardware the documented offering leaves \
                 out must refuse the create, got {status} ({}) {body}",
                error_type(&body)
            );
            assert_eq!(
                error_type(&body),
                "ValidationException",
                "case {case:?}: expected a ValidationException, got {body}"
            );
            assert_eq!(
                named_members(&body),
                expected_members,
                "case {case:?}: the refusal must name one entry per host that asked for \
                 undocumented hardware, got {body}"
            );

            // A refused create mints nothing, so no environment of that name exists.
            let (status, listed) = call(&router, "ListEnvironments", &json!({})).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from ListEnvironments, got {status} ({}) {listed}",
                error_type(&listed)
            );
            let names: Vec<&str> = listed["environmentSummaries"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: no environmentSummaries in {listed}"))
                .iter()
                .filter_map(|summary| summary["environmentName"].as_str())
                .collect();
            assert!(
                !names.contains(&environment_name.as_str()),
                "case {case:?}: a refused create must mint no environment, got {names:?}"
            );
        }
    }
}
