// SPDX-License-Identifier: CC0-1.0

//! What a consumer RECOVERS from the authority a repository is published at, and what it can
//! do with what it recovered.
//!
//! The rule under test: **the authority of `Repository$repositoryUri` is the holding
//! registry's own DNS NAME — the owning account's id, the literal `dkr` and `ecr` labels, the
//! registry's Region and then at least one zone label, with no port — so splitting the value on
//! the first `/` and reading those leading labels recovers the registry that holds the
//! repository, and a read ADDRESSED to the registry so recovered reaches that same
//! repository.** The member states what the value is for ("The URI for the repository. You can
//! use this URI for container image `push` and `pull` operations"), so the authority ahead of
//! the first `/` is what a container client dials and what every consumer of the value parses:
//!
//! ```text
//! smithy_query(query="doc",shape="Repository",member="repositoryUri",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
//! ```
//!
//! What this suite adds to its siblings is the CONSUMER's half of that rule. They assert the
//! value the registry publishes — `crate::repository_uri_registry_layout` reads its layout off
//! the response that carries it, `crate::repository_uri_is_dialable_wherever_served` varies the
//! address the emulator is served at, and `crate::published_registry_address` varies the
//! endpoint a call arrived on — while the rows here take what the authority SAYS and spend it:
//! the account its first label names becomes `DescribeRepositories$registryId` ("The Amazon Web
//! Services account ID associated with the registry that contains the repositories to be
//! described") and the Region its fourth label names becomes the Region that read is signed
//! for, and the read has to answer the very repository the URI was published for. An authority
//! whose labels are decorative — a socket, a zone with the identity labels missing, a Region
//! label taken from the caller rather than from the record — cannot survive being used that
//! way, because the read it addresses resolves somewhere else or not at all.
//!
//! The second test closes the defect form this field has regressed into: an authority that is
//! the ADDRESS this process listens on (`<host>:<port>`) rather than a registry's name. The
//! same repository is published by emulators served at four different addresses, and the
//! identity recovered from every one of them has to be the same single `(account, Region)` pair
//! — nothing of the socket an answer was served from may appear in it — so an artifact a
//! consumer derives from the API's own answer (a task definition's `image`, a function's
//! `ImageUri`, a push target) is the same whichever port this emulator happened to bind.
//!
//! The rows differ along what the rule generalises over: the address the emulator is served at
//! (an IPv4 socket, a second port on it, an IPv6 socket, a name of an operator's own), the
//! Region whose registry holds the repository, and the forms `RepositoryName`'s pattern admits.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::wire::{at, emulator_served_at, ok_in_region, REGISTRY_ID};

// The zones AWS publishes its own endpoints in, imported from the sibling suite that spells
// them out rather than copied, so the two cannot drift on what an announced name may not be.
use crate::published_registry_address::AWS_ENDPOINT_DNS_SUFFIXES;

/// The two fixed labels an Amazon ECR registry host carries between the owning account's id
/// and the registry's Region, as the registry URL format `AuthorizationData$proxyEndpoint`
/// documents it (`https://aws_account_id.dkr.ecr.region.amazonaws.com`).
const REGISTRY_LABELS: [&str; 2] = ["dkr", "ecr"];

/// How many digits `Repository$registryId` carries, as its pattern `^[0-9]{12}$` states.
const ACCOUNT_ID_DIGITS: usize = 12;

/// The addresses the rows serve the emulator at: an IPv4 loopback socket, a second port on
/// that interface, an IPv6 loopback socket and a name of an operator's own — the forms a
/// process on this machine is reached by. None of them may contribute anything to the identity
/// a published authority carries.
const SERVED_BASES: [(&str, &str); 4] = [
    ("an IPv4 loopback socket", "https://127.0.0.1:9297"),
    ("another port on that interface", "https://127.0.0.1:34567"),
    ("an IPv6 loopback socket", "https://[::1]:9443"),
    ("a name of an operator's own", "https://registry.emulator.test:8443"),
];

/// The Regions the rows hold repositories in: two commercial Regions and one of GovCloud. The
/// Region keys the stored record, so an authority that took its Region label from anywhere but
/// that record fails the read its own labels address.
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

/// What a consumer READS out of the authority a repository was published at.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Recovered {
    /// The account the authority's first label names — the registry's owner.
    registry_id: String,
    /// The Region the label after the two fixed ones names — the registry that holds it.
    region: String,
    /// The zone the registry is served in: whatever follows those labels.
    zone: String,
}

/// The authority a caller reaches an emulator served at `base` on: the base URL without its
/// scheme, host and port together.
fn served_authority(base: &str) -> &str {
    base.split_once("://")
        .map_or(base, |(_scheme, authority)| authority)
        .trim_end_matches('/')
}

/// The port an emulator served at `base` listens on.
fn served_port(base: &str) -> &str {
    served_authority(base)
        .rsplit_once(':')
        .map_or("", |(_host, port)| port)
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

/// Read the authority `authority` the way a consumer of the member does: the account, the two
/// fixed labels, the Region, and the zone that follows them — or a panic naming the case and
/// the authority that is not a registry's name.
fn recover(case: &str, authority: &str) -> Recovered {
    // The zone carries labels of its own, so only the labels ahead of it are split off.
    let mut labels = authority.splitn(5, '.');
    let registry_id = labels
        .next()
        .unwrap_or_default()
        .to_string();
    assert!(
        registry_id.len() == ACCOUNT_ID_DIGITS
            && registry_id.chars().all(|digit| digit.is_ascii_digit()),
        "case {case:?}: expected a {ACCOUNT_ID_DIGITS}-digit account id as the first label of \
         {authority:?}, got {registry_id:?}"
    );
    for fixed in REGISTRY_LABELS {
        let label = labels.next().unwrap_or_default();
        assert_eq!(
            label, fixed,
            "case {case:?}: expected the label {fixed:?} after the account in {authority:?}, got \
             {label:?}"
        );
    }
    let region = labels.next().unwrap_or_default().to_string();
    assert!(
        !region.is_empty(),
        "case {case:?}: expected the holding Region as a label of {authority:?}, got none"
    );
    let zone = labels.next().unwrap_or_default().to_string();
    assert!(
        !zone.is_empty(),
        "case {case:?}: expected at least one zone label after the Region in {authority:?}, got \
         none"
    );
    Recovered {
        registry_id,
        region,
        zone,
    }
}

/// The authority the `Repository` at `pointer` was published at, and the identity it recovers —
/// held against the identity members the SAME response carries and against the address the
/// answering emulator is served at.
fn published_identity(
    case: &str,
    body: &Value,
    pointer: &str,
    name: &str,
    served_base: &str,
) -> (String, Recovered) {
    let uri = text(case, body, &format!("{pointer}/repositoryUri"));
    // A consumer splits the value on the FIRST `/`: the authority it dials ahead of it, the
    // repository it asks for after it.
    let (authority, path) = uri
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: {uri:?} names no repository path"));
    assert_eq!(
        path, name,
        "case {case:?}: expected the path of {uri:?} to be the repository name {name:?}, got \
         {path:?}"
    );
    // A registry's NAME carries no port, so it is never the socket this process listens on.
    assert!(
        !authority.contains(':'),
        "case {case:?}: a registry's name carries no port, got {authority:?}"
    );
    let port = served_port(served_base);
    assert!(
        !port.is_empty(),
        "case {case:?}: every served address of this table carries a port, got {served_base:?}"
    );
    assert!(
        !authority.contains(port),
        "case {case:?}: expected nothing of the served socket in {authority:?}, which carries \
         the port {port:?} this emulator listens on"
    );
    for suffix in AWS_ENDPOINT_DNS_SUFFIXES {
        assert!(
            !authority.to_ascii_lowercase().ends_with(suffix),
            "case {case:?}: {authority:?} is a name under {suffix:?} — a zone AWS publishes its \
             own endpoints in, which nothing here answers for"
        );
    }

    let recovered = recover(case, authority);
    // The registry the authority names is the one reported BESIDE it, off the same record.
    let registry_id = text(case, body, &format!("{pointer}/registryId"));
    assert_eq!(
        recovered.registry_id, registry_id,
        "case {case:?}: expected the first label of {authority:?} to be the registryId reported \
         beside it, {registry_id:?}"
    );
    let region = arn_region(case, &text(case, body, &format!("{pointer}/repositoryArn")));
    assert_eq!(
        recovered.region, region,
        "case {case:?}: expected the Region label of {authority:?} to be the Region its ARN \
         names, {region:?}"
    );

    (authority.to_string(), recovered)
}

/// RULE: the identity recovered from a published authority ADDRESSES the registry that holds
/// the repository — a read scoped to the account that authority names, signed for the Region it
/// names, answers the very repository the URI was published for, with the same URI.
#[tokio::test]
async fn the_registry_a_published_authority_names_answers_for_the_repository() {
    for (served_case, served_base) in SERVED_BASES {
        let router = emulator_served_at(served_base);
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
                let (authority, recovered) =
                    published_identity(&case, &created, "/repository", name, served_base);
                assert_eq!(
                    recovered.region, region,
                    "case {case:?}: expected {authority:?} to name the Region the repository was \
                     created in"
                );

                let described = ok_in_region(
                    &router,
                    &case,
                    region,
                    "DescribeRepositories",
                    &json!({"repositoryNames": [name]}),
                )
                .await;
                let (read_authority, read) =
                    published_identity(&case, &described, "/repositories/0", name, served_base);
                assert_eq!(
                    (read_authority.as_str(), &read),
                    (authority.as_str(), &recovered),
                    "case {case:?}: expected the read to publish the authority the create did"
                );

                // Now SPEND what the authority said: the account it names scopes the read, and
                // the Region it names is the Region that read is signed for. Addressing the
                // registry an authority names has to reach the repository it was published for.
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
                    "case {case:?}: expected the registry {authority:?} names to answer for \
                     {name:?}, got {answered_name:?}"
                );
                let answered_uri = text(&case, &addressed, "/repositories/0/repositoryUri");
                assert_eq!(
                    answered_uri,
                    format!("{authority}/{name}"),
                    "case {case:?}: expected the read addressed to {} in {} to publish the URI \
                     the authority was recovered from",
                    recovered.registry_id,
                    recovered.region
                );
            }
        }
    }
}

/// RULE: the registry an authority names is a property of the repository's own record, so the
/// identity it carries is the same whichever address the answering emulator is served at — the
/// socket an answer came from contributes nothing to it.
#[tokio::test]
async fn the_recovered_identity_does_not_move_with_the_socket_the_answer_came_from() {
    let region = HOLDING_REGIONS[0];
    let name = REPOSITORY_NAMES[1];
    // Every identity recovered, and every authority published, across the served addresses.
    let mut identities: BTreeSet<Recovered> = BTreeSet::new();
    let mut authorities: BTreeSet<String> = BTreeSet::new();

    for (served_case, served_base) in SERVED_BASES {
        let case = format!("{served_case}, {region}, repository {name}");
        let router = emulator_served_at(served_base);
        let created = ok_in_region(
            &router,
            &case,
            region,
            "CreateRepository",
            &json!({"repositoryName": name}),
        )
        .await;
        let (authority, recovered) =
            published_identity(&case, &created, "/repository", name, served_base);
        identities.insert(Recovered {
            registry_id: recovered.registry_id,
            region: recovered.region,
            // The zone a name sits over is where this emulator announces its own names, which
            // IS a property of the address it is served at; the identity ahead of it is not.
            zone: String::new(),
        });
        authorities.insert(authority);
    }

    let expected = BTreeSet::from([Recovered {
        registry_id: REGISTRY_ID.to_string(),
        region: region.to_string(),
        zone: String::new(),
    }]);
    assert_eq!(
        identities, expected,
        "case {region:?}, repository {name:?}: expected every served address to publish the one \
         registry holding the repository, got {identities:?}"
    );
    // One name, however many sockets answered for it: the zone the identity sits over is the
    // one the answering address announces, so every authority published carries that same
    // registry ahead of its zone and nothing of the socket it was answered from.
    let identity_labels = format!("{REGISTRY_ID}.dkr.ecr.{region}.");
    for authority in &authorities {
        assert!(
            authority.starts_with(&identity_labels) && authority.len() > identity_labels.len(),
            "case {region:?}, repository {name:?}: expected {authority:?} to carry the labels \
             {identity_labels:?} of the registry holding it, followed by a zone"
        );
    }
}
