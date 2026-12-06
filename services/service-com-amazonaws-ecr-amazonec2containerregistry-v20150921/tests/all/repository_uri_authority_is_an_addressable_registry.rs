// SPDX-License-Identifier: CC0-1.0

//! What a consumer RECOVERS about the registry a repository is published at, and what it can
//! do with what it recovered.
//!
//! The rule under test: **the authority of `Repository$repositoryUri` NAMES the holding
//! registry — its own documented labels over the zone and the port of the socket answering for
//! it, never the address the emulator's own API is served at — and the identity of that
//! registry is reported
//! BESIDE it on the same response, so a read ADDRESSED to the registry so recovered reaches
//! that same repository and is answered with that same URI.** The member states what the value
//! is for ("The URI for the repository. You can use this URI for container image `push` and
//! `pull` operations"), so the authority ahead of the first `/` is what a container client
//! reads the registry off, resolves and DIALS:
//!
//! ```text
//! smithy_query(query="doc",shape="Repository",member="repositoryUri",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
//! ```
//!
//! What this suite adds to its siblings is the CONSUMER's half of that rule. They assert the
//! value the registry publishes — `crate::repository_uri_registry_layout` reads it off the
//! response that carries it, `crate::repository_uri_is_dialable_wherever_served` varies the
//! address the emulator is served at, and `crate::published_registry_address` varies the
//! endpoint a call arrived on — while the rows here take what the response SAYS about the
//! registry and spend it: the account `Repository$registryId` reports becomes
//! `DescribeRepositories$registryId` ("The Amazon Web Services account ID associated with the
//! registry that contains the repositories to be described") and the Region
//! `Repository$repositoryArn` names becomes the Region that read is signed for, and the read
//! has to answer the very repository the URI was published for, at the very same URI. An
//! identity that was decorative — an account or a Region taken from the caller rather than
//! from the record — cannot survive being used that way, because the read it addresses
//! resolves somewhere else or not at all.
//!
//! The second test closes the defect form this field has regressed into: an address that
//! belongs to the ANSWER rather than to the repository. The same repository is created on
//! emulators served at four different addresses, and the identity reported for it has to be the
//! same single `(account, Region)` pair every time — so an artifact a consumer derives from the
//! API's own answer (a task definition's `image`, a function's `ImageUri`, a push target) names
//! the same registry whichever port this emulator happened to bind its API on. The authority
//! published names that registry itself, which is never the socket the API answered on.
//!
//! The rows differ along what the rule generalises over: the address the emulator is served at
//! (an IPv4 socket, a second port on it, an IPv6 socket, a name of an operator's own), the
//! Region whose registry holds the repository, and the forms `RepositoryName`'s pattern admits.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::wire::{
    assert_published_registry_authority, at, emulator_served_at_with_engine, ok_in_region,
    published_registry_authority, REGISTRY_ID,
};

// The zones AWS publishes its own endpoints in, imported from the sibling suite that spells
// them out rather than copied, so the two cannot drift on what an announced name may not be.
use crate::published_registry_address::AWS_ENDPOINT_DNS_SUFFIXES;

/// How many digits `Repository$registryId` carries, as its pattern `^[0-9]{12}$` states.
const ACCOUNT_ID_DIGITS: usize = 12;

/// The addresses the rows serve the emulator at: an IPv4 loopback socket, a second port on
/// that interface, an IPv6 loopback socket and a name of an operator's own — the forms a
/// process on this machine is reached by. None of them may contribute anything to the identity
/// a published repository carries.
const SERVED_BASES: [(&str, &str); 4] = [
    ("an IPv4 loopback socket", "https://127.0.0.1:9297"),
    ("another port on that interface", "https://127.0.0.1:34567"),
    ("an IPv6 loopback socket", "https://[::1]:9443"),
    ("a name of an operator's own", "https://registry.emulator.test:8443"),
];

/// The Regions the rows hold repositories in: two commercial Regions and one of GovCloud. The
/// Region keys the stored record, so an identity that took its Region from anywhere but that
/// record fails the read it addresses.
const HOLDING_REGIONS: [&str; 3] = ["us-east-1", "ap-south-1", "us-gov-west-1"];

/// The repository names the rows span, which are the forms `RepositoryName`'s pattern allows —
/// `^[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*(\/[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*)*$` with
/// `@length(min: 2, max: 256)`: the shortest it admits, a namespaced one, and one carrying the
/// punctuation it allows:
///
/// ```text
/// smithy_query(query="shape",shape="RepositoryName",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
/// ```
const REPOSITORY_NAMES: [&str; 3] = ["ab", "org/team/app", "a.b_c--d"];

/// What a consumer READS about the registry a repository was published for, off the response
/// that carries the address.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Recovered {
    /// The account `Repository$registryId` reports — the registry's owner.
    registry_id: String,
    /// The Region `Repository$repositoryArn` names — the registry that holds it.
    region: String,
}

/// The authority a caller reaches an emulator served at `base` on: the base URL without its
/// scheme, host and port together.
fn served_authority(base: &str) -> &str {
    base.split_once("://")
        .map_or(base, |(_scheme, authority)| authority)
        .trim_end_matches('/')
}

/// The string at `pointer`, or a panic naming the case and the body that carried none.
fn text(case: &str, body: &Value, pointer: &str) -> String {
    at(body, pointer)
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string at {pointer}, got {body}"))
        .to_string()
}

/// The Region a repository ARN names: its fourth colon-separated field, as the member
/// documents the layout ("the `arn:aws:ecr` namespace, followed by the region of the
/// repository, Amazon Web Services account ID of the repository owner, and repository name").
fn arn_region(case: &str, arn: &str) -> String {
    arn.split(':')
        .nth(3)
        .filter(|region| !region.is_empty())
        .unwrap_or_else(|| panic!("case {case:?}: {arn:?} names no Region"))
        .to_string()
}

/// The authority the `Repository` at `pointer` was published at, and the registry identity the
/// same response reports beside it — held against the address the engine recorded for that
/// registry's socket and against the address the answering emulator's API is served at.
fn published_identity(
    case: &str,
    engine: &Arc<engine::InMemoryEngine>,
    body: &Value,
    pointer: &str,
    name: &str,
    served_base: &str,
) -> (String, Recovered) {
    let uri = text(case, body, &format!("{pointer}/repositoryUri"));
    // A consumer splits the value on the FIRST `/`: the address it dials ahead of it, the
    // repository it asks for after it.
    let (authority, path) = uri
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: {uri:?} names no repository path"));
    assert_eq!(
        path, name,
        "case {case:?}: expected the path of {uri:?} to be the repository name {name:?}, got \
         {path:?}"
    );
    // An address a client can dial as it stands, port included.
    assert_published_registry_authority(case, authority);
    for suffix in AWS_ENDPOINT_DNS_SUFFIXES {
        assert!(
            !authority.to_ascii_lowercase().ends_with(suffix),
            "case {case:?}: {authority:?} is a name under {suffix:?} — a zone AWS publishes its \
             own endpoints in, which nothing here answers for"
        );
    }

    // The registry identity, read where a consumer reads it: off the response's own members.
    let registry_id = text(case, body, &format!("{pointer}/registryId"));
    assert!(
        registry_id.len() == ACCOUNT_ID_DIGITS
            && registry_id.chars().all(|digit| digit.is_ascii_digit()),
        "case {case:?}: expected a {ACCOUNT_ID_DIGITS}-digit account id beside {uri:?}, got \
         {registry_id:?}"
    );
    let region = arn_region(case, &text(case, body, &format!("{pointer}/repositoryArn")));

    // The authority is that registry's OWN name — the one the engine recorded for it — and so
    // never the address the emulator's API answered this call on.
    assert_eq!(
        authority,
        published_registry_authority(engine, &region),
        "case {case:?}: expected {uri:?} to be published under the name of the registry of \
         {region:?}, got {authority:?}"
    );
    assert_ne!(
        authority,
        served_authority(served_base),
        "case {case:?}: expected the registry's own name rather than the address this \
         emulator's API is served at, got {authority:?}"
    );

    (
        authority.to_string(),
        Recovered {
            registry_id,
            region,
        },
    )
}

/// RULE: the identity reported beside a published address ADDRESSES the registry that holds
/// the repository — a read scoped to the account that identity names, signed for the Region it
/// names, answers the very repository the URI was published for, with the same URI.
#[tokio::test]
async fn the_registry_a_published_authority_names_answers_for_the_repository() {
    for (served_case, served_base) in SERVED_BASES {
        let (router, engine) = emulator_served_at_with_engine(served_base);
        for region in HOLDING_REGIONS {
            for name in REPOSITORY_NAMES {
                let case = format!("{served_case}, {region}, repository {name}");

                let created = ok_in_region(
                    &router,
                    &case,
                    region,
                    "CreateRepository",
                    &json!({"repositoryName": name}),
                )
                .await;
                let (authority, recovered) = published_identity(
                    &case,
                    &engine,
                    &created,
                    "/repository",
                    name,
                    served_base,
                );
                assert_eq!(
                    recovered.region, region,
                    "case {case:?}: expected the identity beside {authority:?} to name the \
                     Region the repository was created in"
                );

                let described = ok_in_region(
                    &router,
                    &case,
                    region,
                    "DescribeRepositories",
                    &json!({"repositoryNames": [name]}),
                )
                .await;
                let (read_authority, read) = published_identity(
                    &case,
                    &engine,
                    &described,
                    "/repositories/0",
                    name,
                    served_base,
                );
                assert_eq!(
                    (read_authority.as_str(), &read),
                    (authority.as_str(), &recovered),
                    "case {case:?}: expected the read to publish the authority the create did"
                );

                // Now SPEND what the response said: the account it names scopes the read, and
                // the Region it names is the Region that read is signed for. Addressing the
                // registry so named has to reach the repository the address was published for.
                let addressed = ok_in_region(
                    &router,
                    &case,
                    &recovered.region,
                    "DescribeRepositories",
                    &json!({
                        "registryId": recovered.registry_id,
                        "repositoryNames": [name],
                    }),
                )
                .await;
                let answered_name = text(&case, &addressed, "/repositories/0/repositoryName");
                assert_eq!(
                    answered_name, name,
                    "case {case:?}: expected the registry reported beside {authority:?} to \
                     answer for {name:?}, got {answered_name:?}"
                );
                let answered_uri = text(&case, &addressed, "/repositories/0/repositoryUri");
                assert_eq!(
                    answered_uri,
                    format!("{authority}/{name}"),
                    "case {case:?}: expected the read addressed to {} in {} to publish the URI \
                     the identity was recovered from",
                    recovered.registry_id,
                    recovered.region
                );
            }
        }
    }
}

/// RULE: the registry a repository belongs to is a property of the repository's own record, so
/// the identity reported for it is the same whichever address the answering emulator is served
/// at — the socket an answer came from contributes nothing to it.
#[tokio::test]
async fn the_recovered_identity_does_not_move_with_the_socket_the_answer_came_from() {
    let region = HOLDING_REGIONS[0];
    let name = REPOSITORY_NAMES[1];
    // Every identity reported, and every authority published, across the served addresses.
    let mut identities: BTreeSet<Recovered> = BTreeSet::new();
    let mut authorities: BTreeSet<String> = BTreeSet::new();

    for (served_case, served_base) in SERVED_BASES {
        let case = format!("{served_case}, {region}, repository {name}");
        let (router, engine) = emulator_served_at_with_engine(served_base);
        let created = ok_in_region(
            &router,
            &case,
            region,
            "CreateRepository",
            &json!({"repositoryName": name}),
        )
        .await;
        let (authority, recovered) =
            published_identity(&case, &engine, &created, "/repository", name, served_base);
        identities.insert(recovered);
        authorities.insert(authority);
    }

    let expected = BTreeSet::from([Recovered {
        registry_id: REGISTRY_ID.to_string(),
        region: region.to_string(),
    }]);
    assert_eq!(
        identities, expected,
        "case {region:?}, repository {name:?}: expected every served address to report the one \
         registry holding the repository, got {identities:?}"
    );
    // One repository, however many emulators answered for it: each publishes the address ITS
    // OWN core bound for that registry, so every authority is an address a client can dial and
    // none of them is the address the API was reached at.
    for authority in &authorities {
        assert_published_registry_authority(
            &format!("{region}, repository {name}"),
            authority,
        );
    }
}
