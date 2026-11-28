// SPDX-License-Identifier: CC0-1.0

//! The upstream-authentication step of `ValidatePullThroughCacheRule`, end to end over the
//! wire.
//!
//! Every case goes through the router, so it exercises routing, deserialization, the
//! handler, the persisted state and serialization — the same path a client takes.
//!
//! RULE: `isValid` is true only "If Amazon ECR was able to reach the upstream registry and
//! authentication was successful" (smithy_query operation=ValidatePullThroughCacheRule,
//! member isValid), so validation ends on the credential the rule carries being one the
//! upstream registry AUTHENTICATES. A registry authenticates the identities it holds, and
//! the only upstream whose identities are this account's is Amazon ECR — "the IAM role to be
//! assumed by Amazon ECR to authenticate to the ECR upstream registry. This role must be in
//! the same account as the registry that you are configuring" (`customRoleArn`) — while the
//! `credentialArn` secret holds "the credentials to authenticate to the upstream registry",
//! an account AT that registry. A rule whose credential is not authenticated where it is
//! presented reports `isValid: false` with the failure code for that step, and the code for
//! a credential that cannot be RETRIEVED stays reserved for a secret that cannot be read, so
//! an operator can tell the two apart.

use serde_json::{json, Value};

use crate::wire::{
    at, emulator_with_engine, ok, pull_through_cache_failure_code as failure_code,
    seed_credential_secret,
};

/// A Secrets Manager secret ARN in the namespace `CredentialArn`'s modelled pattern states
/// (smithy_query operation=ValidatePullThroughCacheRule, member credentialArn:
/// `^arn:aws(-\w+)*:secretsmanager:[a-zA-Z0-9-:]+:secret:ecr\-pullthroughcache\/[a-zA-Z0-9\/_+=.@-]+$`).
const SECRET: &str =
    "arn:aws:secretsmanager:eu-west-1:000000000000:secret:ecr-pullthroughcache/upstream-AbCdEf";

/// A secret ARN of the same namespace that no secret of this account answers to, which is
/// how a row covers a credential that cannot be retrieved at all.
const ABSENT_SECRET: &str =
    "arn:aws:secretsmanager:eu-west-1:000000000000:secret:ecr-pullthroughcache/absent-AbCdEf";

/// An IAM role ARN for `customRoleArn`, which the model constrains only by length.
const ROLE: &str = "arn:aws:iam::000000000000:role/ecr-pull-through-cache";

/// The failure code of a credential the upstream registry does not authenticate.
const ACCESS_DENIED: &str = "UPSTREAM_REGISTRY_ACCESS_DENIED";

/// The failure code reserved for a credential whose secret cannot be read.
const UNABLE_TO_ACCESS_SECRET: &str = "UNABLE_TO_ACCESS_SECRET";

/// One row of the authentication table: the rule to register, and the `failureCode` its
/// verdict carries — `None` for a rule that validates.
struct Case<'a> {
    name: &'a str,
    prefix: &'a str,
    /// `upstreamRegistry` as the create request carries it; `None` leaves the member out, so
    /// the upstream is resolved from the URL.
    upstream_registry: Option<&'a str>,
    upstream_registry_url: &'a str,
    credential_arn: Option<&'a str>,
    custom_role_arn: Option<&'a str>,
    failure_code: Option<&'a str>,
}

/// The rows span the model's `UpstreamRegistry` values (smithy_query shape=UpstreamRegistry)
/// with the URL syntax the `upstreamRegistryUrl` member documents for each — including
/// upstreams the issue never cited — crossed with what the rule presents upstream: nothing
/// (an upstream ECR caches from anonymously), a role of this account, a credential secret
/// this account holds, a credential secret that cannot be read, and both at once.
fn cases() -> Vec<Case<'static>> {
    vec![
        Case {
            name: "Amazon ECR Public is cached from anonymously, so nothing is presented",
            prefix: "ecr-public-cache",
            upstream_registry: None,
            upstream_registry_url: "public.ecr.aws",
            credential_arn: None,
            custom_role_arn: None,
            failure_code: None,
        },
        Case {
            name: "the Kubernetes registry, named, needs no credential either",
            prefix: "k8s-cache",
            upstream_registry: Some("k8s"),
            upstream_registry_url: "registry.k8s.io",
            credential_arn: None,
            custom_role_arn: None,
            failure_code: None,
        },
        Case {
            name: "Quay caches anonymously, so a credential it does not need changes nothing",
            prefix: "quay-cache",
            upstream_registry: Some("quay"),
            upstream_registry_url: "quay.io",
            credential_arn: Some(SECRET),
            custom_role_arn: None,
            failure_code: None,
        },
        Case {
            name: "an Amazon ECR upstream authenticates the role of this account it assumes",
            prefix: "ecr-cache",
            upstream_registry: None,
            upstream_registry_url: "000000000000.dkr.ecr.us-east-2.amazonaws.com",
            credential_arn: None,
            custom_role_arn: Some(ROLE),
            failure_code: None,
        },
        Case {
            name: "an Amazon ECR upstream is not reached with a credential of a secret",
            prefix: "ecr-secret-cache",
            upstream_registry: Some("ecr"),
            upstream_registry_url: "000000000000.dkr.ecr.us-east-2.amazonaws.com",
            credential_arn: Some(SECRET),
            custom_role_arn: None,
            failure_code: Some(ACCESS_DENIED),
        },
        Case {
            name: "Docker Hub holds its own accounts, so this account's credential is not one",
            prefix: "docker-hub-cache",
            upstream_registry: Some("docker-hub"),
            upstream_registry_url: "registry-1.docker.io",
            credential_arn: Some(SECRET),
            custom_role_arn: None,
            failure_code: Some(ACCESS_DENIED),
        },
        Case {
            name: "GitHub Container Registry, resolved from its URL, holds its own accounts",
            prefix: "ghcr-cache",
            upstream_registry: None,
            upstream_registry_url: "ghcr.io",
            credential_arn: Some(SECRET),
            custom_role_arn: None,
            failure_code: Some(ACCESS_DENIED),
        },
        Case {
            name: "GitLab Container Registry, with a role beside the secret",
            prefix: "gitlab-cache",
            upstream_registry: Some("gitlab-container-registry"),
            upstream_registry_url: "registry.gitlab.com",
            credential_arn: Some(SECRET),
            custom_role_arn: Some(ROLE),
            failure_code: Some(ACCESS_DENIED),
        },
        Case {
            name: "Microsoft Azure Container Registry, under a caller-chosen label",
            prefix: "azure-cache",
            upstream_registry: None,
            upstream_registry_url: "contoso.azurecr.io",
            credential_arn: Some(SECRET),
            custom_role_arn: None,
            failure_code: Some(ACCESS_DENIED),
        },
        Case {
            name: "Chainguard, a registry the model documents no URL for",
            prefix: "chainguard-cache",
            upstream_registry: Some("chainguard"),
            upstream_registry_url: "cgr.dev",
            credential_arn: Some(SECRET),
            custom_role_arn: None,
            failure_code: Some(ACCESS_DENIED),
        },
        Case {
            name: "a credential that cannot be retrieved never reaches the upstream step",
            prefix: "absent-secret-cache",
            upstream_registry: Some("docker-hub"),
            upstream_registry_url: "registry-1.docker.io",
            credential_arn: Some(ABSENT_SECRET),
            custom_role_arn: None,
            failure_code: Some(UNABLE_TO_ACCESS_SECRET),
        },
        Case {
            name: "a role beside a credential that cannot be retrieved, still the secret's \
                   own verdict",
            prefix: "absent-secret-role-cache",
            upstream_registry: Some("docker-hub"),
            upstream_registry_url: "registry-1.docker.io",
            credential_arn: Some(ABSENT_SECRET),
            custom_role_arn: Some(ROLE),
            failure_code: Some(UNABLE_TO_ACCESS_SECRET),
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
        ("credentialArn", case.credential_arn),
        ("customRoleArn", case.custom_role_arn),
    ];
    for (member, value) in members {
        if let Some(value) = value {
            request[member] = json!(value);
        }
    }
    request
}

#[tokio::test]
async fn a_rules_credential_has_to_be_one_its_upstream_authenticates() {
    let (router, engine) = emulator_with_engine();
    // The secret the rows with a RETRIEVABLE credential name, where Secrets Manager keeps
    // it; `ABSENT_SECRET` is deliberately placed nowhere.
    seed_credential_secret(&engine, SECRET, false);

    for case in cases() {
        ok(
            &router,
            case.name,
            "CreatePullThroughCacheRule",
            &create_request(&case),
        )
        .await;

        let validated = ok(
            &router,
            case.name,
            "ValidatePullThroughCacheRule",
            &json!({"ecrRepositoryPrefix": case.prefix}),
        )
        .await;
        assert_eq!(
            at(&validated, "/isValid"),
            json!(case.failure_code.is_none()),
            "case {:?}: expected isValid {}, got {validated:?}",
            case.name,
            case.failure_code.is_none()
        );
        assert_eq!(
            failure_code(case.name, &validated).as_deref(),
            case.failure_code,
            "case {:?}: expected the failure code {:?}, got {:?}",
            case.name,
            case.failure_code,
            failure_code(case.name, &validated)
        );

        // The two failure classes are the distinction the code carries, so neither answer
        // names the other one.
        let failure = at(&validated, "/failure").as_str().unwrap_or_default().to_string();
        for other in [ACCESS_DENIED, UNABLE_TO_ACCESS_SECRET] {
            assert!(
                case.failure_code == Some(other) || !failure.contains(other),
                "case {:?}: the failure must name only its own class, got {failure:?}",
                case.name
            );
        }
        // And the verdict is about the rule: the service answering the call is not part of
        // it.
        for forbidden in ["emulator", "outbound", "egress", "could not be verified"] {
            assert!(
                !failure.to_lowercase().contains(forbidden),
                "case {:?}: the failure must describe the rule, not the service answering \
                 the call, got {failure:?}",
                case.name
            );
        }

        // Validating is a read: the second call answers the same verdict, and the stored
        // rule it was read off is untouched.
        let again = ok(
            &router,
            case.name,
            "ValidatePullThroughCacheRule",
            &json!({"ecrRepositoryPrefix": case.prefix}),
        )
        .await;
        assert_eq!(
            again, validated,
            "case {:?}: validating twice answers the same verdict, got {again:?}",
            case.name
        );
    }
}

#[tokio::test]
async fn a_rebound_credential_is_judged_against_the_upstream_the_rule_names() {
    // A rule's credential is updatable, and the verdict follows the credential the rule
    // CURRENTLY stores: the rows walk one rule's credential from a secret that cannot be
    // read to one that can, and the verdict moves off the secret-access class onto the
    // upstream-authentication one.
    const REBOUND_SECRET: &str =
        "arn:aws:secretsmanager:eu-west-1:000000000000:secret:ecr-pullthroughcache/rebound-AbCdEf";

    let (router, engine) = emulator_with_engine();
    let prefix = "rebind-cache";
    ok(
        &router,
        "the rule under test",
        "CreatePullThroughCacheRule",
        &json!({
            "ecrRepositoryPrefix": prefix,
            "upstreamRegistry": "docker-hub",
            "upstreamRegistryUrl": "registry-1.docker.io",
            "credentialArn": ABSENT_SECRET,
        }),
    )
    .await;

    let verdict = ok(
        &router,
        "a credential no secret answers to",
        "ValidatePullThroughCacheRule",
        &json!({"ecrRepositoryPrefix": prefix}),
    )
    .await;
    assert_eq!(
        failure_code("a credential no secret answers to", &verdict).as_deref(),
        Some(UNABLE_TO_ACCESS_SECRET),
        "an unreadable credential is reported as the secret it cannot read, got {verdict:?}"
    );

    // Rebound onto a secret this account holds: the credential now reads, so validation
    // reaches the upstream it is presented to.
    seed_credential_secret(&engine, REBOUND_SECRET, false);
    ok(
        &router,
        "the rebind",
        "UpdatePullThroughCacheRule",
        &json!({"ecrRepositoryPrefix": prefix, "credentialArn": REBOUND_SECRET}),
    )
    .await;

    let verdict = ok(
        &router,
        "a readable credential the upstream does not authenticate",
        "ValidatePullThroughCacheRule",
        &json!({"ecrRepositoryPrefix": prefix}),
    )
    .await;
    assert_eq!(
        at(&verdict, "/credentialArn"),
        json!(REBOUND_SECRET),
        "the verdict is read off the credential the rule now stores, got {verdict:?}"
    );
    assert_eq!(
        at(&verdict, "/isValid"),
        json!(false),
        "a credential the upstream does not authenticate leaves the rule invalid, got \
         {verdict:?}"
    );
    assert_eq!(
        failure_code(
            "a readable credential the upstream does not authenticate",
            &verdict
        )
        .as_deref(),
        Some(ACCESS_DENIED),
        "a readable credential moves the verdict onto the upstream step, got {verdict:?}"
    );
}
