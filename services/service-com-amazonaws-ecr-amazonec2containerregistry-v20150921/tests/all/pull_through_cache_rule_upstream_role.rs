// SPDX-License-Identifier: CC0-1.0

//! The upstream role a pull through cache rule carries, end to end over the wire.
//!
//! Every case goes through the router, so it exercises routing, deserialization, the
//! handler, the persisted state and serialization — the same path a client takes.
//!
//! RULE: a member the model declares on a pull through cache rule is persisted from the
//! request that sets it and reported by every operation whose own shape declares it — so
//! `upstreamRoleArn` (smithy_query shape=PullThroughCacheRule, member upstreamRoleArn: "the
//! ARN of the IAM role that Amazon ECR assumes to authenticate to the Amazon ECR Public
//! Premium upstream registry") is answered by the create, the describe, the validate and the
//! delete of the rule it was stored on, and replaced only by an update that carries it. The
//! member states its own two preconditions — "you can use this parameter only for the Amazon
//! ECR Public Premium upstream registry, and it requires `customRoleArn`"
//! (smithy_query query=doc shape=CreatePullThroughCacheRuleRequest member=upstreamRoleArn) —
//! so a request that would store it on any other rule is refused, and the upstream it IS
//! stored for is resolved either from the `upstreamRegistry` the request names or from the
//! URL the `upstreamRegistryUrl` doc gives for that registry, like every other upstream.

use serde_json::{json, Value};

use crate::wire::{at, emulator_with_engine, ok, refused, seed_credential_secret};

/// The registry endpoint the `upstreamRegistryUrl` member documents for the Amazon ECR
/// Public Premium upstream. Read the member's whole per-registry list with
/// `smithy_query(query="doc", shape="CreatePullThroughCacheRuleRequest",
/// member="upstreamRegistryUrl")` against this crate's snapshot (it is one long line, so a
/// line-wise text search of it finds nothing); its entry reads "Amazon ECR Public Premium
/// (`ecr-public-premium`) – `ecr-premium.aws.com`, the registry endpoint for Amazon ECR
/// Public Premium images", and the same list is rendered into
/// `src/ops/create_pull_through_cache_rule.rs`'s header.
const PREMIUM_URL: &str = "ecr-premium.aws.com";

/// The `UpstreamRegistry` value naming that upstream (smithy_query shape=UpstreamRegistry).
const PREMIUM_REGISTRY: &str = "ecr-public-premium";

/// The IAM role ARN a rule's `customRoleArn` carries, which the model constrains only by
/// length.
const CUSTOM_ROLE: &str = "arn:aws:iam::000000000000:role/ecr-pull-through-cache";

/// The IAM role ARN a rule's `upstreamRoleArn` carries — the role assumed THROUGH
/// `customRoleArn`, so it is a role of its own.
const UPSTREAM_ROLE: &str = "arn:aws:iam::000000000000:role/ecr-premium-upstream";

/// A second one, so a rule's upstream role is visibly the one last stored for it.
const OTHER_UPSTREAM_ROLE: &str = "arn:aws:iam::000000000000:role/ecr-premium-other";

/// A Secrets Manager secret ARN in the namespace `CredentialArn`'s modelled pattern states
/// (smithy_query operation=CreatePullThroughCacheRule, member credentialArn:
/// `^arn:aws(-\w+)*:secretsmanager:[a-zA-Z0-9-:]+:secret:ecr\-pullthroughcache\/[a-zA-Z0-9\/_+=.@-]+$`).
const SECRET: &str =
    "arn:aws:secretsmanager:eu-west-1:000000000000:secret:ecr-pullthroughcache/upstream-AbCdEf";

/// The wire error code a parameter outside what the operation accepts is refused with
/// (smithy_query operation=CreatePullThroughCacheRule: `InvalidParameterException`,
/// httpError 400).
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The wire error code an upstream registry ECR cannot cache from is refused with
/// (smithy_query operation=CreatePullThroughCacheRule:
/// `UnsupportedUpstreamRegistryException`, httpError 400).
const UNSUPPORTED_UPSTREAM_REGISTRY: &str = "UnsupportedUpstreamRegistryException";

/// One row of the create table: the rule to register, and the upstream role it must report
/// back everywhere.
struct Case<'a> {
    name: &'a str,
    prefix: &'a str,
    /// `upstreamRegistry` as the request carries it; `None` leaves the member out, so the
    /// upstream is the one the URL resolves to.
    upstream_registry: Option<&'a str>,
    upstream_registry_url: &'a str,
    custom_role_arn: Option<&'a str>,
    upstream_role_arn: Option<&'a str>,
}

/// The create table: Amazon ECR Public Premium rules that differ along what the rule
/// generalises over — whether the upstream is NAMED or resolved from the URL the model
/// documents for it, how that URL is written, whether the rule carries the roles at all (a
/// premium rule that carries neither is reached with Amazon ECR's own service-linked role:
/// "if you omit both `customRoleArn` and `upstreamRoleArn`, Amazon ECR uses its
/// service-linked role", smithy_query query=doc shape=UpdatePullThroughCacheRuleRequest
/// member=upstreamRoleArn) — and a prefix written with the trailing slash the prefix doc
/// allows.
fn create_cases() -> Vec<Case<'static>> {
    vec![
        Case {
            name: "the upstream named, both roles carried",
            prefix: "premium-named",
            upstream_registry: Some(PREMIUM_REGISTRY),
            upstream_registry_url: PREMIUM_URL,
            custom_role_arn: Some(CUSTOM_ROLE),
            upstream_role_arn: Some(UPSTREAM_ROLE),
        },
        Case {
            name: "the upstream resolved from the URL the model documents for it",
            prefix: "premium-resolved",
            upstream_registry: None,
            upstream_registry_url: PREMIUM_URL,
            custom_role_arn: Some(CUSTOM_ROLE),
            upstream_role_arn: Some(OTHER_UPSTREAM_ROLE),
        },
        Case {
            name: "the URL written with the trailing slash",
            prefix: "premium-url-written/",
            upstream_registry: None,
            upstream_registry_url: "ecr-premium.aws.com/",
            custom_role_arn: Some(CUSTOM_ROLE),
            upstream_role_arn: Some(UPSTREAM_ROLE),
        },
        Case {
            name: "a custom role with no upstream role beside it",
            prefix: "premium-custom-only",
            upstream_registry: Some(PREMIUM_REGISTRY),
            upstream_registry_url: PREMIUM_URL,
            custom_role_arn: Some(CUSTOM_ROLE),
            upstream_role_arn: None,
        },
        Case {
            name: "neither role, the upstream reached with the service-linked role",
            prefix: "premium-service-linked",
            upstream_registry: Some(PREMIUM_REGISTRY),
            upstream_registry_url: PREMIUM_URL,
            custom_role_arn: None,
            upstream_role_arn: None,
        },
    ]
}

/// The `CreatePullThroughCacheRule` request one row describes.
fn create_request(case: &Case<'_>) -> Value {
    let mut request = json!({
        "ecrRepositoryPrefix": case.prefix,
        "upstreamRegistryUrl": case.upstream_registry_url,
    });
    let members = [
        ("upstreamRegistry", case.upstream_registry),
        ("customRoleArn", case.custom_role_arn),
        ("upstreamRoleArn", case.upstream_role_arn),
    ];
    for (member, value) in members {
        if let Some(value) = value {
            request[member] = json!(value);
        }
    }
    request
}

/// What a rule's `upstreamRoleArn` must read as on the wire: the value the request carried,
/// or no member at all for a rule that was given none.
fn expected(value: Option<&str>) -> Value {
    value.map_or(Value::Null, |role| json!(role))
}

/// The one rule the registry holds for `prefix`, as `DescribePullThroughCacheRules` reports
/// it.
async fn described(
    router: &::smithy_server_runtime::MultiServiceRouter,
    case: &str,
    prefix: &str,
) -> Value {
    let body = ok(
        router,
        case,
        "DescribePullThroughCacheRules",
        &json!({"ecrRepositoryPrefixes": [prefix]}),
    )
    .await;
    at(&body, "/pullThroughCacheRules/0")
}

#[tokio::test]
async fn the_upstream_role_a_rule_was_created_with_is_what_every_read_of_it_reports() {
    let (router, _engine) = emulator_with_engine();

    for case in create_cases() {
        let want = expected(case.upstream_role_arn);
        let created = ok(
            &router,
            case.name,
            "CreatePullThroughCacheRule",
            &create_request(&case),
        )
        .await;
        assert_eq!(
            at(&created, "/upstreamRoleArn"),
            want,
            "case {:?}: the create reports the upstreamRoleArn it stored, got {:?}",
            case.name,
            at(&created, "/upstreamRoleArn")
        );

        // The read-back of the same record agrees with the create.
        let rule = described(&router, case.name, case.prefix).await;
        assert_eq!(
            at(&rule, "/upstreamRoleArn"),
            want,
            "case {:?}: the described rule reports the stored upstreamRoleArn, got {rule:?}",
            case.name
        );

        // So does the verdict operation, which reports the rule beside the verdict.
        let validated = ok(
            &router,
            case.name,
            "ValidatePullThroughCacheRule",
            &json!({"ecrRepositoryPrefix": case.prefix}),
        )
        .await;
        assert_eq!(
            at(&validated, "/upstreamRoleArn"),
            want,
            "case {:?}: the validate reports the stored upstreamRoleArn, got {validated:?}",
            case.name
        );
        // Amazon ECR reaches that upstream with an identity of its own when the rule carries
        // none, so every row's rule is one whose configuration can authenticate there.
        assert_eq!(
            at(&validated, "/isValid"),
            json!(true),
            "case {:?}: an Amazon ECR Public Premium rule validates, got {validated:?}",
            case.name
        );

        // And the delete, which answers with the record it removed.
        let deleted = ok(
            &router,
            case.name,
            "DeletePullThroughCacheRule",
            &json!({"ecrRepositoryPrefix": case.prefix}),
        )
        .await;
        assert_eq!(
            at(&deleted, "/upstreamRoleArn"),
            want,
            "case {:?}: the delete reports the removed rule's upstreamRoleArn, got {deleted:?}",
            case.name
        );
    }
}

#[tokio::test]
async fn an_update_replaces_the_upstream_role_only_when_it_carries_one() {
    // Each row: what the update carries, and the upstream role the rule must report after
    // it. The rule under test is about a member an update replaces, so the rows span an
    // update that sets it, one that sets it beside the other role, and ones that carry no
    // upstream role at all.
    let updates: Vec<(&str, &str, Value, Option<&str>)> = vec![
        (
            "the upstream role replaced",
            "premium-replace",
            json!({"upstreamRoleArn": OTHER_UPSTREAM_ROLE}),
            Some(OTHER_UPSTREAM_ROLE),
        ),
        (
            "both roles at once",
            "premium-both",
            json!({"customRoleArn": CUSTOM_ROLE, "upstreamRoleArn": OTHER_UPSTREAM_ROLE}),
            Some(OTHER_UPSTREAM_ROLE),
        ),
        (
            "an update carrying only the other role",
            "premium-other-only",
            json!({"customRoleArn": CUSTOM_ROLE}),
            Some(UPSTREAM_ROLE),
        ),
        (
            "an update carrying no role at all",
            "premium-none",
            json!({}),
            Some(UPSTREAM_ROLE),
        ),
    ];

    let (router, _engine) = emulator_with_engine();
    for (case, prefix, patch, want) in &updates {
        ok(
            &router,
            case,
            "CreatePullThroughCacheRule",
            &json!({
                "ecrRepositoryPrefix": prefix,
                "upstreamRegistry": PREMIUM_REGISTRY,
                "upstreamRegistryUrl": PREMIUM_URL,
                "customRoleArn": CUSTOM_ROLE,
                "upstreamRoleArn": UPSTREAM_ROLE,
            }),
        )
        .await;

        let mut request = json!({"ecrRepositoryPrefix": prefix});
        for (member, value) in patch.as_object().into_iter().flatten() {
            request[member] = value.clone();
        }
        let updated = ok(&router, case, "UpdatePullThroughCacheRule", &request).await;
        assert_eq!(
            at(&updated, "/upstreamRoleArn"),
            expected(*want),
            "case {case:?}: the update reports the upstreamRoleArn the rule now carries, \
             got {updated:?}"
        );

        // What the update stored is what the next read of the same record reports.
        let rule = described(&router, case, prefix).await;
        assert_eq!(
            at(&rule, "/upstreamRoleArn"),
            expected(*want),
            "case {case:?}: the described rule reports the updated upstreamRoleArn, got \
             {rule:?}"
        );
    }
}

#[tokio::test]
async fn an_upstream_role_outside_its_two_preconditions_is_refused_by_the_create() {
    // Each row: the rule a create would store, and the precondition it breaks. The upstream
    // rows span the other upstreams a rule can cache from — one that serves anonymously, one
    // that authenticates its callers, and Amazon ECR itself resolved from its own URL
    // syntax — because the member is for ONE upstream and no other.
    let refusals: Vec<(&str, Value, &str)> = vec![
        (
            "an anonymous upstream",
            json!({
                "ecrRepositoryPrefix": "public-cache",
                "upstreamRegistry": "ecr-public",
                "upstreamRegistryUrl": "public.ecr.aws",
                "customRoleArn": CUSTOM_ROLE,
                "upstreamRoleArn": UPSTREAM_ROLE,
            }),
            PREMIUM_ONLY_MESSAGE,
        ),
        (
            "an upstream that authenticates its callers",
            json!({
                "ecrRepositoryPrefix": "docker-hub-cache",
                "upstreamRegistry": "docker-hub",
                "upstreamRegistryUrl": "registry-1.docker.io",
                "credentialArn": SECRET,
                "upstreamRoleArn": UPSTREAM_ROLE,
            }),
            PREMIUM_ONLY_MESSAGE,
        ),
        (
            "Amazon ECR itself, resolved from its own URL syntax",
            json!({
                "ecrRepositoryPrefix": "ecr-cache",
                "upstreamRegistryUrl": "000000000000.dkr.ecr.us-east-2.amazonaws.com",
                "customRoleArn": CUSTOM_ROLE,
                "upstreamRoleArn": UPSTREAM_ROLE,
            }),
            PREMIUM_ONLY_MESSAGE,
        ),
        (
            "the premium upstream with no customRoleArn to assume it through",
            json!({
                "ecrRepositoryPrefix": "premium-no-custom",
                "upstreamRegistry": PREMIUM_REGISTRY,
                "upstreamRegistryUrl": PREMIUM_URL,
                "upstreamRoleArn": UPSTREAM_ROLE,
            }),
            "Invalid input: upstreamRoleArn requires customRoleArn to be specified",
        ),
        (
            "the premium upstream resolved from its URL, with an empty customRoleArn",
            json!({
                "ecrRepositoryPrefix": "premium-empty-custom",
                "upstreamRegistryUrl": PREMIUM_URL,
                "customRoleArn": "",
                "upstreamRoleArn": UPSTREAM_ROLE,
            }),
            "Invalid input: upstreamRoleArn requires customRoleArn to be specified",
        ),
    ];

    let (router, engine) = emulator_with_engine();
    seed_credential_secret(&engine, SECRET, false);

    for (case, request, message) in &refusals {
        let body = refused(
            &router,
            case,
            "CreatePullThroughCacheRule",
            request,
            INVALID_PARAMETER,
        )
        .await;
        assert_eq!(
            at(&body, "/message"),
            json!(message),
            "case {case:?}: the refusal states the precondition the request broke, got \
             {body:?}"
        );

        // A refused create stored nothing: the registry holds no rule for that prefix.
        let prefix = at(request, "/ecrRepositoryPrefix");
        let described = ok(&router, case, "DescribePullThroughCacheRules", &json!({})).await;
        let rules = at(&described, "/pullThroughCacheRules");
        assert_eq!(
            rules,
            json!([]),
            "case {case:?}: the refused create of {prefix} stored nothing, got {rules:?}"
        );
    }
}

#[tokio::test]
async fn an_upstream_role_the_update_cannot_store_is_refused() {
    let (router, engine) = emulator_with_engine();
    seed_credential_secret(&engine, SECRET, false);

    // A rule of another upstream: its `upstreamRoleArn` is as unstorable through an update
    // as it is through the create that would have set it.
    ok(
        &router,
        "the docker-hub rule",
        "CreatePullThroughCacheRule",
        &json!({
            "ecrRepositoryPrefix": "docker-hub-cache",
            "upstreamRegistry": "docker-hub",
            "upstreamRegistryUrl": "registry-1.docker.io",
            "credentialArn": SECRET,
        }),
    )
    .await;
    // A premium rule reached through a secret rather than a role, so it is a rule whose
    // credentials may be updated and that has no `customRoleArn` to assume a role through.
    ok(
        &router,
        "the premium rule with no custom role",
        "CreatePullThroughCacheRule",
        &json!({
            "ecrRepositoryPrefix": "premium-secret",
            "upstreamRegistry": PREMIUM_REGISTRY,
            "upstreamRegistryUrl": PREMIUM_URL,
            "credentialArn": SECRET,
        }),
    )
    .await;
    // A premium rule whose roles are both in place, so what an update of it is refused for
    // is the value it carries rather than a precondition of the rule.
    ok(
        &router,
        "the premium rule with both roles",
        "CreatePullThroughCacheRule",
        &json!({
            "ecrRepositoryPrefix": "premium-roles",
            "upstreamRegistryUrl": PREMIUM_URL,
            "customRoleArn": CUSTOM_ROLE,
            "upstreamRoleArn": UPSTREAM_ROLE,
        }),
    )
    .await;

    let refusals: Vec<(&str, &str, Value, &str)> = vec![
        (
            "a rule of another upstream",
            "docker-hub-cache",
            json!({"upstreamRoleArn": UPSTREAM_ROLE}),
            PREMIUM_ONLY_MESSAGE,
        ),
        (
            "a premium rule with no customRoleArn to assume it through",
            "premium-secret",
            json!({"upstreamRoleArn": UPSTREAM_ROLE}),
            "Invalid input: upstreamRoleArn requires customRoleArn to be specified",
        ),
        (
            "a value that is no IAM role ARN",
            "premium-roles",
            json!({"upstreamRoleArn": "ecr-premium-upstream"}),
            "Invalid role ARN supplied in request.",
        ),
    ];

    for (case, prefix, patch, message) in &refusals {
        let mut request = json!({"ecrRepositoryPrefix": prefix});
        for (member, value) in patch.as_object().into_iter().flatten() {
            request[member] = value.clone();
        }
        let body = refused(
            &router,
            case,
            "UpdatePullThroughCacheRule",
            &request,
            INVALID_PARAMETER,
        )
        .await;
        assert_eq!(
            at(&body, "/message"),
            json!(message),
            "case {case:?}: the refusal states what the update could not store, got {body:?}"
        );

        // A refused update stored nothing: the rule still reports what it carried.
        let rule = described(&router, case, prefix).await;
        let want = match *prefix {
            "premium-roles" => json!(UPSTREAM_ROLE),
            _ => Value::Null,
        };
        assert_eq!(
            at(&rule, "/upstreamRoleArn"),
            want,
            "case {case:?}: the refused update left the rule's upstreamRoleArn alone, got \
             {rule:?}"
        );
    }
}

/// The sentence a request that would store `upstreamRoleArn` on a rule of any other
/// upstream is refused with.
const PREMIUM_ONLY_MESSAGE: &str = "Invalid input: upstreamRoleArn can only be specified \
                                    for a pull through cache rule whose upstream registry \
                                    is ecr-public-premium";

#[tokio::test]
async fn which_upstream_a_url_resolves_to_decides_whether_an_upstream_role_may_be_stored() {
    // A rule that names no `upstreamRegistry` is judged by the registry its URL resolves to,
    // and `upstreamRoleArn` is accepted for ONE of those registries — so whether a create
    // carrying that member is accepted is an observation of which upstream each documented
    // URL resolves to, row by row. The hosts are the per-registry syntax the
    // `upstreamRegistryUrl` member documents (the list rendered into
    // `src/ops/create_pull_through_cache_rule.rs`'s header: public.ecr.aws,
    // ecr-premium.aws.com, registry-1.docker.io, ghcr.io, registry.gitlab.com,
    // registry.k8s.io, <custom>.azurecr.io, quay.io and
    // <accountId>.dkr.ecr.<region>.amazonaws.com), plus one host that documentation gives
    // for no registry at all. Every row carries a `customRoleArn`, so no row is refused for
    // reaching an upstream that authenticates its callers with nothing to authenticate with.
    let rows: Vec<(&str, &str, &str, Option<&str>)> = vec![
        ("ecr-public", "res-public", "public.ecr.aws", None),
        (
            "ecr-public-premium",
            "res-premium",
            PREMIUM_URL,
            Some(UPSTREAM_ROLE),
        ),
        ("docker-hub", "res-docker", "registry-1.docker.io", None),
        ("github-container-registry", "res-ghcr", "ghcr.io", None),
        (
            "gitlab-container-registry",
            "res-gitlab",
            "registry.gitlab.com",
            None,
        ),
        ("k8s", "res-k8s", "registry.k8s.io", None),
        ("quay", "res-quay", "quay.io", None),
        (
            "azure-container-registry",
            "res-azure",
            "myregistry.azurecr.io",
            None,
        ),
        (
            "ecr",
            "res-ecr",
            "000000000000.dkr.ecr.us-east-2.amazonaws.com",
            None,
        ),
    ];

    let (router, _engine) = emulator_with_engine();
    for (case, prefix, url, accepted) in &rows {
        let request = json!({
            "ecrRepositoryPrefix": prefix,
            "upstreamRegistryUrl": url,
            "customRoleArn": CUSTOM_ROLE,
            "upstreamRoleArn": UPSTREAM_ROLE,
        });
        match accepted {
            // The one upstream the role is assumed for: the create stores it, and the rule
            // reports it back.
            Some(role) => {
                let created = ok(&router, case, "CreatePullThroughCacheRule", &request).await;
                assert_eq!(
                    at(&created, "/upstreamRoleArn"),
                    json!(role),
                    "case {case:?}: the URL resolves to the upstream the role is assumed \
                     for, so the create stores it, got {created:?}"
                );
                let rule = described(&router, case, prefix).await;
                assert_eq!(
                    at(&rule, "/upstreamRoleArn"),
                    json!(role),
                    "case {case:?}: the stored rule reports the upstream role, got {rule:?}"
                );
            }
            // Every other documented URL resolves to another upstream, which the member
            // cannot be stored for.
            None => {
                let body = refused(
                    &router,
                    case,
                    "CreatePullThroughCacheRule",
                    &request,
                    INVALID_PARAMETER,
                )
                .await;
                assert_eq!(
                    at(&body, "/message"),
                    json!(PREMIUM_ONLY_MESSAGE),
                    "case {case:?}: the URL resolves to another upstream, so the role is \
                     refused, got {body:?}"
                );
            }
        }
    }

    // And a host that documentation gives for no upstream at all names no registry to cache
    // from, which is refused before any member of the rule is judged — so the acceptance
    // above is a resolution of the documented host rather than a hole that takes anything.
    refused(
        &router,
        "a host documented for no upstream registry",
        "CreatePullThroughCacheRule",
        &json!({
            "ecrRepositoryPrefix": "res-lookalike",
            "upstreamRegistryUrl": "ecr-premium.example.com",
            "customRoleArn": CUSTOM_ROLE,
            "upstreamRoleArn": UPSTREAM_ROLE,
        }),
        UNSUPPORTED_UPSTREAM_REGISTRY,
    )
    .await;
}
