// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a configuration change does to a domain whose CREATE is still
//! being applied, driven over the real wire path — a `restJson1` request through the
//! multi-service router into the mounted service — so what is asserted is what a client sees.
//!
//! ONE rule:
//!
//! > the service applies one change of a domain at a time, so a domain that still has work in
//! > flight reports itself processing with no address published and REFUSES a further
//! > configuration change — `400` `ValidationException` with the service's one sentence for
//! > that condition — and that refusal stores nothing: every option a later read reports is
//! > exactly the one the create established, whichever option the refused call named; the same
//! > call is accepted, and its value stored, once the work the clock owed has landed.
//!
//! The rows span what the rule generalises over — the OPTION the refused change names, over
//! the whole shared change table ([`super::domain_lifecycle::change_rows`]): a cluster
//! structure, an EBS structure, a policy string, a free-form map, a snapshot structure, an
//! enum, a `LogType`-keyed map and a software-update structure. Each row is checked both
//! ways: refused and storing nothing while the create is in flight, accepted and stored once
//! it has landed.
//!
//! Each domain is created publishing one log type to a granted log group, so the map rows act
//! on an option that already carries an enabled destination rather than on an empty one, and
//! the refused change adds a SECOND log type — the shape a client that turns on slow logs
//! while a domain is still coming up sends.
//!
//! The in-flight half of every row is read with the record held resting in the state the
//! create left it in ([`super::domain_lifecycle::provisioning_in_flight`]), so it is about
//! the projection and not about how fast the host runs; the settled half is read after the
//! condition a client polls for has held ([`super::domain_lifecycle::settled_domain`]).
//!
//! The harness, the baseline create body and the change table come from
//! [`super::domain_lifecycle`]; this suite adds no second copy of any of them.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    change_already_in_progress, PROCESSING_STATUS_CREATING,
};

use super::domain_lifecycle::{
    baseline_create, change_rows, completed, error_code, log_group_arn, provisioning_in_flight,
    publishes_an_address, settled_domain, string_member, Emulator, CHANGE_LOG_GROUP,
};

/// The log type every domain here is created publishing: `LogType`'s `ES_APPLICATION_LOGS`
/// (`smithy_query(query="shape",shape="com.amazonaws.opensearch#LogType")`), delivered to the
/// group the harness grants this service delivery into.
const CREATED_LOG_TYPE: &str = "ES_APPLICATION_LOGS";

/// The `CreateDomain` body for one row: the baseline configuration, publishing
/// [`CREATED_LOG_TYPE`] to the granted group — so the option the log-publishing row of the
/// change table names already carries an enabled destination before any change is asked for.
fn create_body(name: &str) -> Value {
    let mut body = baseline_create(name);
    body["LogPublishingOptions"] = json!({
        CREATED_LOG_TYPE: {
            "Enabled": true,
            "CloudWatchLogsLogGroupArn": log_group_arn(CHANGE_LOG_GROUP),
        },
    });
    body
}

/// Every option container the change table acts on, as `DescribeDomainConfig` reports its
/// stored value — the whole of what a refused change must leave alone, not just the option
/// that change named.
async fn stored_options(emulator: &Emulator, name: &str, case: &str) -> BTreeMap<String, Value> {
    let answer = emulator.describe_config(name).await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected 200 from DescribeDomainConfig, got {} with {:?}",
        answer.status, answer.body
    );
    let config = &answer.body["DomainConfig"];
    change_rows()
        .into_iter()
        .map(|(option, _, _)| (option.to_string(), config[option]["Options"].clone()))
        .collect()
}

/// The `DomainStatus` `DescribeDomain` reports for `name`.
async fn described(emulator: &Emulator, name: &str, case: &str) -> Value {
    let answer = emulator.describe(name).await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected 200 from DescribeDomain, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["DomainStatus"].clone()
}

#[tokio::test]
async fn a_change_refused_while_a_domain_is_created_leaves_every_option_as_the_create_set_it() {
    let emulator = Emulator::with_log_groups();
    // An enabled log-publishing option delivers into a group that EXISTS and that grants this
    // service delivery, so the group is brought into being before any domain publishes to it.
    emulator.created_log_group(CHANGE_LOG_GROUP).await;

    let rows = change_rows();
    for index in 0..rows.len() {
        let name = format!("refused-create-{index}");
        let answer = emulator.create(create_body(&name)).await;
        assert_eq!(
            answer.status, 200,
            "case CreateDomain({name:?}): expected 200, got {} with {:?}",
            answer.status, answer.body
        );
    }

    // === while the create is still being applied: refused, and nothing stored ===
    let mut established: Vec<BTreeMap<String, Value>> = Vec::new();
    for (index, (option, value, _)) in rows.iter().enumerate() {
        let option: &str = option;
        let name = format!("refused-create-{index}");
        let case = format!("UpdateDomainConfig({option}, while the create is in flight)");
        // The row is about the projection a domain being created answers from, so the record
        // is held resting in the state the create left it in.
        provisioning_in_flight(&emulator, &name);

        let before = stored_options(&emulator, &name, &case).await;

        let status = described(&emulator, &name, &case).await;
        assert_eq!(
            (
                status["Processing"].as_bool(),
                string_member(&status, "DomainProcessingStatus", &case).as_str(),
                publishes_an_address(&status),
            ),
            (Some(true), PROCESSING_STATUS_CREATING, false),
            "case {case}: a domain whose create is still being applied is processing with no \
             address published, got {status:?}"
        );

        let refused = emulator
            .update_config(&name, json!({ option: value.clone() }))
            .await;
        assert_eq!(
            (refused.status, error_code(&refused).as_str()),
            (400, "ValidationException"),
            "case {case}: expected the change in flight to serialize the next one, got {} with \
             {:?}",
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.body["message"].as_str(),
            change_already_in_progress().message.as_deref(),
            "case {case}: expected the service's sentence for a change already in progress, got \
             {:?}",
            refused.body
        );

        // The refused call stored NOTHING: every option is the one the create established,
        // the option it named among them.
        let after = stored_options(&emulator, &name, &case).await;
        assert_eq!(
            after, before,
            "case {case}: a refused change must store nothing, got {after:?} rather than \
             {before:?}"
        );
        // And the log-publishing map still holds exactly the log type the create turned on:
        // the refused change added no second one.
        let published = after["LogPublishingOptions"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            published.keys().cloned().collect::<Vec<String>>(),
            vec![CREATED_LOG_TYPE.to_string()],
            "case {case}: expected only the log type the create turned on, got {published:?}"
        );

        established.push(before);
    }

    // === once the provisioning the clock owed has landed: still the create's configuration,
    // and the same change accepted ===
    for (index, (option, value, _)) in rows.iter().enumerate() {
        let option: &str = option;
        let name = format!("refused-create-{index}");
        let case = format!("UpdateDomainConfig({option}, once the create has landed)");

        let settled = settled_domain(&emulator, &name).await;
        assert!(
            publishes_an_address(&settled),
            "case {case}: a provisioned domain publishes the address a client submits requests \
             to, got {settled:?}"
        );

        let landed = stored_options(&emulator, &name, &case).await;
        assert_eq!(
            landed, established[index],
            "case {case}: the configuration a settled domain reports is the one its create \
             established, got {landed:?} rather than {:?}",
            established[index]
        );

        // The refusal was about the state and nothing else: the same change is accepted on a
        // domain with nothing in flight, and the value it names is what a later read reports.
        let accepted = emulator
            .update_config(&name, json!({ option: value.clone() }))
            .await;
        assert_eq!(
            accepted.status, 200,
            "case {case}: expected the change to be accepted on a settled domain, got {} with \
             {:?}",
            accepted.status,
            accepted.body
        );
        let changed = stored_options(&emulator, &name, &case).await;
        assert_eq!(
            changed[option],
            completed(option, value),
            "case {case}: expected the accepted change to be stored, got {:?}",
            changed[option]
        );
        for (other, held) in &established[index] {
            if other == option {
                continue;
            }
            assert_eq!(
                changed[other], *held,
                "case {case}: an accepted change replaces only the option it names, but {other} \
                 moved to {:?} from {held:?}",
                changed[other]
            );
        }
    }
}
