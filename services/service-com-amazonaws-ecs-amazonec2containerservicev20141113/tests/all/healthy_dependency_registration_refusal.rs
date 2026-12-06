// SPDX-License-Identifier: CC0-1.0

//! What a registration whose startup dependencies can never be met EARNS, driven end to end
//! over the shared wire harness in [`crate::ecs_wire`].
//!
//! RULE under test: **a container definition list in which any `dependsOn` entry carries the
//! condition `HEALTHY` while the container of the same list it names declares no `healthCheck`
//! is refused with `ClientException` and the one sentence Amazon ECS states for that class, and
//! the refusal persists nothing — the family's revision numbering continues as if the call had
//! never been made. The rule is about EVERY such entry, whichever container of the list
//! declares it, wherever in that container's dependency list it sits, and however the two
//! containers are ordered.**
//!
//! Sources: `smithy_query(query="shape",shape="ContainerDependency")` — `containerName` and
//! `condition` are both required — and `smithy_query(query="shape",shape="ContainerCondition")`,
//! whose `HEALTHY` value documents the requirement this suite is about: it "validates that the
//! dependent container passes its Docker health check before permitting other containers to
//! start. This requires that the dependent container has health checks configured".
//! `ContainerDefinition$healthCheck` is optional, so only the service can hold the pairing.
//! `smithy_query(query="operation",operation="RegisterTaskDefinition")` models `ClientException`
//! at HTTP 400 and `TaskDefinition$revision` ("the revision of the task in a particular family …
//! each time that you register a new revision of a task definition in the same family, the
//! revision value always increases by one").
//!
//! [`crate::container_definition_startup_rules`] spans the four conditions and which container
//! is probed; the rows here differ along what that table holds fixed — HOW MANY dependencies one
//! container declares and which of them is the unmeetable one, WHICH container of a longer list
//! declares it, and the revision numbering a family carries ACROSS refused and accepted
//! registrations.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{list, ok, refusal, service, string};

/// The refusal class `RegisterTaskDefinition` models for a request it can build no revision
/// from.
const CLIENT_EXCEPTION: &str = "ClientException";

/// The sentence a `HEALTHY` dependency on an unprobed container earns, fixed text for the whole
/// class: it interpolates neither container's name nor the position of the dependency.
const HEALTHY_NEEDS_HEALTH_CHECK: &str =
    "A dependency container with HEALTHY condition must have health check configured";

/// One container definition: a name, an image and a memory reservation, plus whatever `extra`
/// members the row adds.
fn container(name: &str, extra: Value) -> Value {
    let mut definition = json!({
        "name": name,
        "image": "public.ecr.aws/docker/library/busybox:1.36",
        "memory": 128,
    });
    crate::ecs_wire::with_members(&mut definition, extra);
    definition
}

/// A container that IS probed — `HealthCheck$command` is the shape's one required member, so
/// what a row is about is whether the check is declared at all.
fn probed(name: &str) -> Value {
    container(
        name,
        json!({ "healthCheck": { "command": ["CMD-SHELL", "exit 0"] } }),
    )
}

/// A container that declares the dependencies `waits` states and no health check of its own.
fn waiting(name: &str, waits: Value) -> Value {
    container(name, json!({ "dependsOn": waits }))
}

/// One `ContainerDependency`.
fn depends(container_name: &str, condition: &str) -> Value {
    json!({ "containerName": container_name, "condition": condition })
}

/// Register `containers` under `family` and answer the revision number the family minted.
async fn register_revision(
    router: &MultiServiceRouter,
    family: &str,
    containers: Value,
    case: &str,
) -> i64 {
    let body = ok(
        router,
        "RegisterTaskDefinition",
        json!({ "family": family, "containerDefinitions": containers }),
        case,
    )
    .await;
    body["taskDefinition"]["revision"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: expected an integer revision, got {body}"))
}

/// Register `containers` under `family`, expecting the refusal this suite is about.
async fn register_refused(
    router: &MultiServiceRouter,
    family: &str,
    containers: Value,
    case: &str,
) {
    let (code, message) = refusal(
        router,
        "RegisterTaskDefinition",
        json!({ "family": family, "containerDefinitions": containers }),
        case,
    )
    .await;
    assert_eq!(
        code, CLIENT_EXCEPTION,
        "case {case:?}: expected a {CLIENT_EXCEPTION}, got {code:?} with {message:?}"
    );
    assert_eq!(
        message, HEALTHY_NEEDS_HEALTH_CHECK,
        "case {case:?}: expected the fixed sentence {HEALTHY_NEEDS_HEALTH_CHECK:?}, got \
         {message:?}"
    );
}

/// The revisions of `family` the account holds, as `ListTaskDefinitions` reports them.
async fn revisions(router: &MultiServiceRouter, family: &str, case: &str) -> Vec<String> {
    let listed = ok(
        router,
        "ListTaskDefinitions",
        json!({ "familyPrefix": family }),
        case,
    )
    .await;
    list(&listed, "taskDefinitionArns", case)
        .iter()
        .map(|arn| {
            arn.as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected ARN strings, got {arn}"))
                .to_string()
        })
        .collect()
}

#[tokio::test]
async fn every_healthy_dependency_of_the_list_is_weighed_against_the_container_it_names() {
    let router = service();

    // (case, the containers the registration carries, whether it is refused). The rows differ
    // along how many dependencies one container declares, which of them names an unprobed
    // container, which container of the list declares them, and the order of the list.
    let rows: &[(&str, Value, bool)] = &[
        (
            "the second of two dependencies names an unprobed container",
            json!([
                probed("ready"),
                container("plain", json!({})),
                waiting(
                    "app",
                    json!([depends("ready", "HEALTHY"), depends("plain", "HEALTHY")]),
                ),
            ]),
            true,
        ),
        (
            "an unmeetable dependency beside conditions that ask for no probe",
            json!([
                container("plain", json!({})),
                waiting(
                    "app",
                    json!([
                        depends("plain", "START"),
                        depends("plain", "SUCCESS"),
                        depends("plain", "HEALTHY"),
                    ]),
                ),
            ]),
            true,
        ),
        (
            "the last container of three declares it",
            json!([
                probed("first"),
                container("second", json!({})),
                waiting("third", json!([depends("second", "HEALTHY")])),
            ]),
            true,
        ),
        (
            "a chain whose far end is unprobed",
            json!([
                container("data", json!({})),
                waiting(
                    "cache",
                    json!([depends("data", "HEALTHY")]),
                ),
                waiting("app", json!([depends("cache", "START")])),
            ]),
            true,
        ),
        (
            "the unprobed container listed after the one that waits",
            json!([
                waiting("app", json!([depends("plain", "HEALTHY")])),
                container("plain", json!({})),
            ]),
            true,
        ),
        (
            "two dependencies, both on probed containers",
            json!([
                probed("ready"),
                probed("alsoready"),
                waiting(
                    "app",
                    json!([depends("ready", "HEALTHY"), depends("alsoready", "HEALTHY")]),
                ),
            ]),
            false,
        ),
        (
            "a chain of probed containers",
            json!([
                probed("data"),
                container(
                    "cache",
                    json!({
                        "healthCheck": { "command": ["CMD-SHELL", "exit 0"] },
                        "dependsOn": [depends("data", "HEALTHY")],
                    }),
                ),
                waiting("app", json!([depends("cache", "HEALTHY")])),
            ]),
            false,
        ),
        (
            "every condition but HEALTHY on an unprobed container",
            json!([
                container("plain", json!({})),
                waiting(
                    "app",
                    json!([
                        depends("plain", "START"),
                        depends("plain", "COMPLETE"),
                        depends("plain", "SUCCESS"),
                    ]),
                ),
            ]),
            false,
        ),
    ];

    for (index, (case, containers, refused)) in rows.iter().enumerate() {
        let family = format!("healthydeps{index}");
        if *refused {
            register_refused(&router, &family, containers.clone(), case).await;
            let held = revisions(&router, &family, case).await;
            assert!(
                held.is_empty(),
                "case {case:?}: a refused registration creates no revision of {family}, got \
                 {held:?}"
            );
            continue;
        }
        let revision = register_revision(&router, &family, containers.clone(), case).await;
        assert_eq!(
            revision, 1,
            "case {case:?}: expected the first revision of {family}, got {revision}"
        );
        // Read it back through the API: what a registration the rule admits stores is the
        // dependency list the request spelled.
        let described = ok(
            &router,
            "DescribeTaskDefinition",
            json!({ "taskDefinition": format!("{family}:{revision}") }),
            case,
        )
        .await;
        let stored = list(&described["taskDefinition"], "containerDefinitions", case);
        let requested = containers
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: the row carries a container list"));
        for container in requested {
            let name = string(container, "name", case);
            let read_back = stored
                .iter()
                .find(|definition| definition["name"] == json!(name))
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected the {name} container back, got {described}")
                });
            assert_eq!(
                read_back["dependsOn"], container["dependsOn"],
                "case {case:?}: expected {name}'s dependencies back as registered, got \
                 {described}"
            );
        }
    }
}

#[tokio::test]
async fn a_refused_registration_does_not_advance_the_family_revision_counter() {
    let router = service();
    let family = "healthydepscounter";
    let unmeetable = json!([
        container("plain", json!({})),
        waiting("app", json!([depends("plain", "HEALTHY")])),
    ]);
    let meetable = json!([
        probed("plain"),
        waiting("app", json!([depends("plain", "HEALTHY")])),
    ]);

    // A refusal BEFORE the family exists leaves the first accepted registration as revision 1:
    // the counter a client pinning `family:N` resolves against is the count of revisions the
    // service actually persisted.
    register_refused(&router, family, unmeetable.clone(), "before any revision").await;
    let first = register_revision(&router, family, meetable.clone(), "the first revision").await;
    assert_eq!(
        first, 1,
        "case \"the first revision\": expected revision 1 after a refused registration, got \
         {first}"
    );

    // And refusals BETWEEN accepted registrations advance nothing either, however many of them
    // there are.
    for attempt in 0..3 {
        let case = format!("refusal {attempt} between revisions");
        register_refused(&router, family, unmeetable.clone(), &case).await;
    }
    let second = register_revision(&router, family, meetable, "the second revision").await;
    assert_eq!(
        second, 2,
        "case \"the second revision\": expected revision 2, got {second}"
    );

    let held = revisions(&router, family, "the family listing").await;
    assert_eq!(
        held.len(),
        2,
        "case \"the family listing\": expected the two accepted revisions, got {held:?}"
    );
    for (index, arn) in held.iter().enumerate() {
        let revision = index + 1;
        assert!(
            arn.ends_with(&format!("{family}:{revision}")),
            "case \"the family listing\": expected {family}:{revision}, got {arn:?}"
        );
    }
}
