// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the VALUES a stage variable may be stored with, over the calls
//! that set one and the reads that report it.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. The emulator, the request builder and the
//! `CreateRestApi`/`CreateDeployment`/`CreateStage`/`GetStage`/PATCH helpers are this
//! crate's existing harness, reused from `rest_api_lifecycle`, `stage_lifecycle`,
//! `stage_variable_value_refusal` and `patch_updates`.
//!
//! The RULE under test: a stage variable's value is spelled from alphanumeric characters
//! and the symbols API Gateway names as the ones a value may carry — ' ', '-', '.', '_',
//! ':', '/', '?', '&', '=' and ',' (the service's own refusal of a rejected value
//! enumerates them) together with the '~' and '#' the member's documented pattern adds —
//! so a value a SPACE appears in is stored verbatim and read back verbatim, by every call
//! that sets a stage variable, while a value carrying a character from outside that set
//! (the empty value included) is refused with the sentence naming the map key it was set
//! under, and the NAME half keeps its own set of "alphanumeric and underscore characters".
//!
//! The tables span what the rule generalises over: WHERE the spaces sit in the value (one
//! space, several, beside other punctuation, leading and trailing), the length of the
//! value, WHICH call carried it (`CreateStage`, the stage `CreateDeployment` creates, a
//! `/variables/{name}` patch, a canary's `stageVariableOverrides`), and the character
//! classes that are still outside the set.

use serde_json::json;
use service_com_amazonaws_apigateway_backplanecontrolservice::state::CACHE_CLUSTER_NOT_AVAILABLE;

use crate::patch_updates::patch;
use crate::rest_api_lifecycle::{assert_failure, Gateway};
use crate::stage_lifecycle::get_stage;
use crate::stage_variable_value_refusal::{
    api_with_a_deployment, create_stage, invalid_stage_variable_value,
};

/// The space-bearing values: rows differ in where the spaces sit, how many there are and
/// what punctuation of the set rides beside them.
fn space_bearing_rows() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        ("one space between two words", "greeting", "hello world"),
        ("a single space as the whole value", "gap", " "),
        (
            "several spaces in a sentence",
            "notice",
            "out of service until noon",
        ),
        (
            "a space beside the other symbols of the set",
            "mixed",
            "a b-c.d_e:f/g?h&i=j,k",
        ),
        ("a leading space", "indented", " beta"),
        ("a trailing space", "padded", "beta "),
        ("two spaces in a row", "doubled", "beta  release"),
    ]
}

#[tokio::test]
async fn a_space_bearing_stage_variable_is_created_and_read_back_verbatim() {
    let gateway = Gateway::new();
    let (api, deployment) = api_with_a_deployment(&gateway, "variable-value-spaces").await;

    for (index, (case, name, value)) in space_bearing_rows().iter().enumerate() {
        let stage = format!("spaced{index}");
        let created = create_stage(
            &gateway,
            &api,
            &stage,
            &deployment,
            json!({ "variables": { *name: *value } }),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {case}: expected 201 from CreateStage, got {} with {:?}",
            created.status, created.body
        );
        assert_eq!(
            created.body["variables"][*name].as_str(),
            Some(*value),
            "case {case}: expected the value stored verbatim, got {:?}",
            created.body["variables"]
        );
        // The rest of the created stage's view is the one a stage with no cache cluster
        // and no settings has, so the accepted value did not cost the record anything.
        for (member, expected) in [
            ("stageName", json!(stage)),
            ("deploymentId", json!(deployment)),
            ("cacheClusterEnabled", json!(false)),
            ("cacheClusterStatus", json!(CACHE_CLUSTER_NOT_AVAILABLE)),
            ("methodSettings", json!({})),
            ("tracingEnabled", json!(false)),
        ] {
            assert_eq!(
                created.body[member], expected,
                "case {case}: expected {member} {expected:?}, got {:?}",
                created.body[member]
            );
        }
        assert!(
            created.body["createdDate"].is_number() && created.body["lastUpdatedDate"].is_number(),
            "case {case}: expected both timestamps, got {:?}",
            created.body
        );

        // The read-back of that stage reports it, with the value still carrying its
        // spaces: the create landed in the store rather than being answered from the
        // request.
        let read = get_stage(&gateway, &api, &stage).await;
        assert_eq!(
            read.status, 200,
            "case {case} / GetStage: expected 200, got {} with {:?}",
            read.status, read.body
        );
        assert_eq!(
            read.body, created.body,
            "case {case} / GetStage: expected the stored stage {:?}, got {:?}",
            created.body, read.body
        );
    }
}

#[tokio::test]
async fn every_call_that_sets_a_stage_variable_stores_a_space_bearing_value() {
    let gateway = Gateway::new();
    let (api, deployment) = api_with_a_deployment(&gateway, "variable-value-space-paths").await;
    let name = "greeting";
    let value = "hello world";

    // A stage that already exists, for the patch path to address.
    let live = create_stage(&gateway, &api, "live", &deployment, json!({})).await;
    assert_eq!(
        live.status, 201,
        "case CreateStage(live): expected 201, got {} with {:?}",
        live.status, live.body
    );

    let staged = create_stage(
        &gateway,
        &api,
        "by_create",
        &deployment,
        json!({ "variables": { name: value } }),
    )
    .await;
    let canaried = create_stage(
        &gateway,
        &api,
        "by_canary",
        &deployment,
        json!({
            "canarySettings": {
                "percentTraffic": 10.0,
                "useStageCache": false,
                "stageVariableOverrides": { name: value },
            },
        }),
    )
    .await;
    let deployed = gateway
        .call(
            "POST",
            &format!("/restapis/{api}/deployments"),
            Some(json!({ "stageName": "by_deployment", "variables": { name: value } })),
        )
        .await;
    // A canary release deployment is made over a stage that already exists, so the stage
    // this row's canary overrides ride onto is created first.
    let canary_staged =
        create_stage(&gateway, &api, "by_deployment_canary", &deployment, json!({})).await;
    assert_eq!(
        canary_staged.status, 201,
        "case CreateStage(by_deployment_canary): expected 201, got {} with {:?}",
        canary_staged.status, canary_staged.body
    );
    let deployed_canary = gateway
        .call(
            "POST",
            &format!("/restapis/{api}/deployments"),
            Some(json!({
                "stageName": "by_deployment_canary",
                "canarySettings": {
                    "percentTraffic": 10.0,
                    "useStageCache": false,
                    "stageVariableOverrides": { name: value },
                },
            })),
        )
        .await;
    let patched = patch(
        &gateway,
        &format!("/restapis/{api}/stages/live"),
        vec![json!({ "op": "replace", "path": format!("/variables/{name}"), "value": value })],
    )
    .await;

    for (case, answer, expected_status) in [
        ("CreateStage variables", &staged, 201),
        (
            "CreateStage canarySettings.stageVariableOverrides",
            &canaried,
            201,
        ),
        ("CreateDeployment variables", &deployed, 201),
        (
            "CreateDeployment canarySettings.stageVariableOverrides",
            &deployed_canary,
            201,
        ),
        ("UpdateStage /variables/{name}", &patched, 200),
    ] {
        assert_eq!(
            answer.status, expected_status,
            "case {case}: expected {expected_status}, got {} with {:?}",
            answer.status, answer.body
        );
    }

    // Each call's own stage reports the value where that call set it: the stage's own
    // variables, or the canary's overrides of them.
    for (case, stage, path) in [
        ("CreateStage variables", "by_create", "variables"),
        (
            "CreateStage canarySettings.stageVariableOverrides",
            "by_canary",
            "canary",
        ),
        ("CreateDeployment variables", "by_deployment", "variables"),
        (
            "CreateDeployment canarySettings.stageVariableOverrides",
            "by_deployment_canary",
            "canary",
        ),
        ("UpdateStage /variables/{name}", "live", "variables"),
    ] {
        let read = get_stage(&gateway, &api, stage).await;
        assert_eq!(
            read.status, 200,
            "case {case} / GetStage({stage}): expected 200, got {} with {:?}",
            read.status, read.body
        );
        let stored = match path {
            "canary" => read.body["canarySettings"]["stageVariableOverrides"][name].clone(),
            _ => read.body["variables"][name].clone(),
        };
        assert_eq!(
            stored.as_str(),
            Some(value),
            "case {case} / GetStage({stage}): expected the stored value, got {:?}",
            read.body
        );
    }
}

#[tokio::test]
async fn a_value_outside_the_set_is_still_refused_and_the_name_keeps_its_own_set() {
    let gateway = Gateway::new();
    let (api, deployment) = api_with_a_deployment(&gateway, "variable-value-space-bounds").await;

    // Rows: one character class per row from outside the VALUE set — the empty value, a
    // quote, a percent escape, non-ASCII, a tab and a newline (whitespace other than the
    // space the set admits) — each refused by the key it was set under. The tab and the
    // newline are what the space row above would look like if the set admitted whitespace
    // rather than the one symbol.
    let rows: Vec<(&str, &str, &str)> = vec![
        ("an empty value", "emptyVar", ""),
        ("a quote in the value", "quoted", "it's"),
        ("a percent escape in the value", "escaped", "a%20b"),
        ("a non-ASCII value", "city", "münchen"),
        ("a tab in the value", "tabbed", "hello\tworld"),
        ("a newline in the value", "lined", "hello\nworld"),
    ];
    for (index, (case, name, value)) in rows.iter().enumerate() {
        let stage = format!("outside{index}");
        let answer = create_stage(
            &gateway,
            &api,
            &stage,
            &deployment,
            json!({ "variables": { *name: *value } }),
        )
        .await;
        assert_failure(&answer, 400, "BadRequestException", case);
        let expected = invalid_stage_variable_value(name);
        assert_eq!(
            answer.body["message"].as_str(),
            Some(expected.as_str()),
            "case {case}: expected {expected:?}, got {:?}",
            answer.body["message"]
        );
        assert_failure(
            &get_stage(&gateway, &api, &stage).await,
            404,
            "NotFoundException",
            &format!("{case} / GetStage after the refusal"),
        );
    }

    // The NAME half is a set of its own — "alphanumeric and underscore characters" — so a
    // space in a name is still outside it, whatever the value set admits.
    let named = create_stage(
        &gateway,
        &api,
        "spaced-name",
        &deployment,
        json!({ "variables": { "bad name": "hello world" } }),
    )
    .await;
    assert_failure(
        &named,
        400,
        "BadRequestException",
        "a space in the variable name",
    );
    assert_failure(
        &get_stage(&gateway, &api, "spaced-name").await,
        404,
        "NotFoundException",
        "a space in the variable name / GetStage after the refusal",
    );
}
