// SPDX-License-Identifier: CC0-1.0

//! What a configuration change enumerates for the option blocks that carry a MAP, driven
//! over the real wire path: a `restJson1` request through the multi-service router into the
//! mounted service, so what is asserted is what a client sees.
//!
//! ONE rule:
//!
//! > a change enumerates one entry per property it is applying that the domain holds a value
//! > for, as `<Name> : <value>`, and the value of a map-valued option block is that block's
//! > whole stored map as a compact JSON object — so the advanced options the change is
//! > applying are enumerated as the map the domain holds, last of the list, while an option
//! > block the domain holds no value for (the placement of a domain reached on a public
//! > endpoint) is enumerated nowhere at all. `PendingProperties` while the change is in
//! > flight and `CompletedProperties` once it has landed are the same list by the same rule.
//!
//! The rows span what the rule generalises over: the CONTENT of the map — only the two
//! options the service sets on every domain, one option added to them, two added, and a
//! create that overrides one of the service's own defaults — and whether the domain holds a
//! placement at all, since that is the block whose absence the rule is about.
//!
//! The expected text of an entry is read off the domain's own configuration rather than
//! written out here, so what is asserted is that the change states the map the domain
//! holds; the names of the two options the service sets itself are `AdvancedOptions`'
//! documented ones (`smithy_query(query="shape",
//! shape="com.amazonaws.opensearch#CreateDomainRequest", member="AdvancedOptions")`).
//!
//! The harness and the settle poll come from [`crate::domain_lifecycle`] and the
//! change-progress read from [`crate::change_progress`]; this suite adds no second copy of
//! them.

use serde_json::{json, Value};

use crate::change_progress::{progress_status, string_list};
use crate::domain_lifecycle::{provisioning_in_flight, settled_domain, Emulator};

/// The two advanced options the service sets on every domain it provisions, whatever the
/// create named: "Note the use of a string rather than a boolean" for their values.
const SERVICE_SET_OPTIONS: [&str; 2] = [
    "override_main_response_version",
    "rest.action.multi.allow_explicit_index",
];

/// One domain to create: the name a failure reports it by, the `AdvancedOptions` the create
/// carries, and whether it is placed inside a VPC.
struct Row {
    case: &'static str,
    domain: &'static str,
    advanced_options: Option<Value>,
    placed_in_a_vpc: bool,
}

/// The rows: what the map holds, and whether the domain holds a placement.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a create that named no advanced option",
            domain: "advanced-none",
            advanced_options: None,
            placed_in_a_vpc: false,
        },
        Row {
            case: "a create that added one advanced option",
            domain: "advanced-one",
            advanced_options: Some(json!({ "indices.fielddata.cache.size": "40" })),
            placed_in_a_vpc: false,
        },
        Row {
            case: "a create that added two advanced options",
            domain: "advanced-two",
            advanced_options: Some(json!({
                "indices.fielddata.cache.size": "25",
                "indices.query.bool.max_clause_count": "1024",
            })),
            placed_in_a_vpc: false,
        },
        Row {
            case: "a create that overrode one of the service's own defaults",
            domain: "advanced-override",
            advanced_options: Some(json!({ "override_main_response_version": "true" })),
            placed_in_a_vpc: false,
        },
        Row {
            case: "a create placed inside a VPC",
            domain: "advanced-vpc",
            advanced_options: Some(json!({ "indices.fielddata.cache.size": "30" })),
            placed_in_a_vpc: true,
        },
    ]
}

/// The `CreateDomain` body for a row.
fn create_body(row: &Row) -> Value {
    let mut body = json!({
        "DomainName": row.domain,
        "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": 1 },
        "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10 },
    });
    if let Some(options) = &row.advanced_options {
        body["AdvancedOptions"] = options.clone();
    }
    if row.placed_in_a_vpc {
        body["VPCOptions"] = json!({
            "SubnetIds": ["subnet-0f0f0000000000001"],
            "SecurityGroupIds": ["sg-0f0f0000000000001"],
        });
    }
    body
}

/// Create the row's domain, leaving the change it started resting in flight, and answer the
/// `AdvancedOptions` map the domain's own configuration reports.
async fn created(emulator: &Emulator, row: &Row) -> Value {
    let answer = emulator.create(create_body(row)).await;
    assert_eq!(
        answer.status, 200,
        "case {} (CreateDomain({:?})): expected 200, got {} with {:?}",
        row.case, row.domain, answer.status, answer.body
    );
    // The list this suite reads is the one the change in flight reports, so the record is
    // left resting in that state rather than racing the call that settles it.
    provisioning_in_flight(emulator, row.domain);
    let config = emulator.describe_config(row.domain).await;
    assert_eq!(
        config.status, 200,
        "case {} (DescribeDomainConfig): expected 200, got {} with {:?}",
        row.case, config.status, config.body
    );
    config.body["DomainConfig"]["AdvancedOptions"]["Options"].clone()
}

/// The `<Name> : <value>` entries of a change's property list.
async fn change_properties(emulator: &Emulator, row: &Row, member: &str) -> Vec<String> {
    let progress = progress_status(emulator, row.domain, None).await;
    string_list(&progress, member, row.case)
}

/// The entries of `properties` naming the property `name`, each with the text it states for
/// it.
fn stated(properties: &[String], name: &str) -> Vec<String> {
    let prefix = format!("{name} : ");
    properties
        .iter()
        .filter(|entry| entry.starts_with(&prefix) || *entry == name)
        .map(|entry| entry[name.len()..].trim_start_matches(" : ").to_owned())
        .collect()
}

/// RULE: the advanced options a change is applying are enumerated as the map the domain
/// holds, in compact JSON, at the end of the change's own property list.
#[tokio::test]
async fn a_change_states_the_advanced_option_map_it_is_applying() {
    let emulator = Emulator::new();

    for row in rows() {
        let case = row.case;
        let held = created(&emulator, &row).await;
        let held_map = held
            .as_object()
            .unwrap_or_else(|| panic!("case {case}: expected an AdvancedOptions map, got {held:?}"));

        // The map the domain holds is the one the create asked for, over the two options the
        // service sets on every domain — so the expectation below is not a vacuous one.
        for option in SERVICE_SET_OPTIONS {
            assert!(
                held_map.contains_key(option),
                "case {case}: the service sets {option:?} on every domain, got {held:?}"
            );
        }
        for (option, value) in row
            .advanced_options
            .as_ref()
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            assert_eq!(
                held_map.get(option),
                Some(value),
                "case {case} ({option}): expected the value the create asked for, got {held:?}"
            );
        }

        let pending = change_properties(&emulator, &row, "PendingProperties").await;
        let states = stated(&pending, "AdvancedOptions");
        let text = match states.as_slice() {
            [text] => text.clone(),
            _ => panic!("case {case}: expected one AdvancedOptions entry, got {pending:?}"),
        };
        // The entry states the map the domain holds — compared as the map it is, since the
        // ORDER two JSON objects spell one map in is no part of the map.
        let stated_map = ::serde_json::from_str::<Value>(&text).unwrap_or_else(|_| {
            panic!("case {case}: expected a JSON object, got {text:?}")
        });
        assert_eq!(
            stated_map, held,
            "case {case}: expected the stored option map, got {text:?}"
        );
        // ... as a COMPACT object: the text carries no separator byte the compact form of
        // that same map does not.
        assert_eq!(
            text,
            ::serde_json::to_string(&stated_map).unwrap_or_default(),
            "case {case}: expected the map as one compact JSON object, got {text:?}"
        );
        assert_eq!(
            pending.last().map(String::as_str),
            Some(format!("AdvancedOptions : {text}").as_str()),
            "case {case}: expected the advanced options last of the list, got {pending:?}"
        );

        // The placement is the block the rule's other half is about: a domain reached on a
        // public endpoint holds nothing in it, so the change enumerates no entry for it,
        // while one placed inside a VPC states the placement it is applying.
        let placements = stated(&pending, "VPCOptions");
        if row.placed_in_a_vpc {
            let text = placements.first().unwrap_or_else(|| {
                panic!("case {case}: expected a VPCOptions entry, got {pending:?}")
            });
            let stated_placement = ::serde_json::from_str::<Value>(text).unwrap_or_else(|_| {
                panic!("case {case}: expected a compact JSON object, got {text:?}")
            });
            assert_eq!(
                stated_placement["SubnetIds"].as_array().map(Vec::len),
                Some(1),
                "case {case}: expected the placement the create named, got {text:?}"
            );
        } else {
            assert!(
                placements.is_empty(),
                "case {case}: a public domain holds no placement, so a change enumerates \
                 none, got {pending:?}"
            );
        }

        // The clock, not the reader, lands the change: the list it reported as pending is the
        // list it reports as completed, by the same rule.
        settled_domain(&emulator, row.domain).await;
        let completed = change_properties(&emulator, &row, "CompletedProperties").await;
        assert_eq!(
            completed, pending,
            "case {case}: expected the properties reported as pending, now completed, got \
             {completed:?}"
        );
    }
}
