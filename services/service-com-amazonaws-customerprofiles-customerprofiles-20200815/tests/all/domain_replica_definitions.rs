// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the replica-definition surface of a domain:
//! `CreateDomainReplicaDefinition` and the operations that serve what it stored
//! (`GetDomainReplicaDefinition`, `ListDomainReplicaDefinitions`,
//! `UpdateDomainReplicaDefinition`).
//!
//! The rule under test: a replica definition is a resource of its domain, identified by the
//! replica `Region`, and that Region is the OTHER Region of the pair replication is supported
//! between — so a create out of one Region of the pair persists a definition for the other
//! Region, and every other `Region`, the domain's own included, is refused
//! `BadRequestException` (400). A domain holds at most one definition and holds none while it
//! holds profiles; the readers report the record the create stored; an update replaces only
//! the dead letter queue (an empty string removing it) and moves `LastUpdatedAt` forward
//! while leaving `Region`, `KmsKey` and `CreatedAt` as the create stored them; and a domain,
//! or a definition of it, that is not stored is `ResourceNotFoundException` (404).
//!
//! Each rule is asserted over a SET of inputs — both directions of the Region pair, several
//! forms of `KmsKey` and `DeadLetterQueueUrl`, and one row per operation for the refusals —
//! rather than for one request. Every case goes through the real router, so what is asserted
//! is the wire behaviour a client sees. The requests are built here rather than through the
//! shared harness because what they vary is the Region the SigV4 credential scope names,
//! which that harness fixes.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

use service_com_amazonaws_customerprofiles_customerprofiles_20200815::EmulatedService;

use crate::domain_profile_lifecycle::{error_code, error_message};

/// The two Regions `CreateDomainReplicaDefinition` documents replication between: "US East
/// (N. Virginia) and US West (Oregon)". Written out here rather than read from the crate, so
/// the test pins the pair the operation's own documentation names.
const PAIR: [&str; 2] = ["us-east-1", "us-west-2"];

/// One emulator behind the real router, reachable from any Region: a single shared engine, so
/// every request in a test observes the same state.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// One request signed for `region`: the credential scope is what says which Region the
    /// caller reached, and the signature itself is never checked — these tests run with
    /// request authentication off, exactly as the emulator does by default.
    async fn send(
        &self,
        region: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let payload = match &body {
            Some(value) => bytes::Bytes::from(serde_json::to_vec(value).expect("serialize body")),
            None => bytes::Bytes::new(),
        };
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/profile/aws4_request, \
             SignedHeaders=host, Signature=0"
        );
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://profile.{region}.amazonaws.com{path}"))
            .header("authorization", authorization)
            .header("content-type", "application/json")
            .body(payload)
            .expect("build request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let value = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, value)
    }

    /// `CreateDomain` in `region`, asserting it succeeded.
    async fn create_domain(&self, region: &str, domain: &str) {
        let (status, body) = self
            .send(
                region,
                "POST",
                &format!("/domains/{domain}"),
                Some(json!({ "DefaultExpirationDays": 90 })),
            )
            .await;
        assert_eq!(
            status, 200,
            "CreateDomain {domain:?} in {region}: expected 200, got {status} {body:?}"
        );
    }

    /// `CreateProfile` in `region`, asserting it succeeded.
    async fn create_profile(&self, region: &str, domain: &str, profile: Value) {
        let (status, body) = self
            .send(
                region,
                "POST",
                &format!("/domains/{domain}/profiles"),
                Some(profile.clone()),
            )
            .await;
        assert_eq!(
            status, 200,
            "CreateProfile {profile:?} in {region}: expected 200, got {status} {body:?}"
        );
    }

    /// `CreateDomainReplicaDefinition`: `POST /domains/{DomainName}/replica-definitions`.
    async fn create_definition(&self, region: &str, domain: &str, body: Value) -> (u16, Value) {
        self.send(
            region,
            "POST",
            &format!("/domains/{domain}/replica-definitions"),
            Some(body),
        )
        .await
    }

    /// `GetDomainReplicaDefinition`:
    /// `GET /domains/{DomainName}/replica-definitions/{Region}`.
    async fn get_definition(&self, region: &str, domain: &str, replica: &str) -> (u16, Value) {
        self.send(
            region,
            "GET",
            &format!("/domains/{domain}/replica-definitions/{replica}"),
            None,
        )
        .await
    }

    /// `UpdateDomainReplicaDefinition`:
    /// `POST /domains/{DomainName}/replica-definitions/{Region}`.
    async fn update_definition(
        &self,
        region: &str,
        domain: &str,
        replica: &str,
        body: Value,
    ) -> (u16, Value) {
        self.send(
            region,
            "POST",
            &format!("/domains/{domain}/replica-definitions/{replica}"),
            Some(body),
        )
        .await
    }

    /// `ListDomainReplicaDefinitions`: `GET /domains/{DomainName}/replica-definitions`, with
    /// the paging parameters the model binds to the query string.
    async fn list_definitions(
        &self,
        region: &str,
        domain: &str,
        max_results: Option<u32>,
    ) -> (u16, Value) {
        let path = match max_results {
            Some(max) => format!("/domains/{domain}/replica-definitions?max-results={max}"),
            None => format!("/domains/{domain}/replica-definitions"),
        };
        self.send(region, "GET", &path, None).await
    }
}

/// The Region a domain in `home` replicates to: the other Region of [`PAIR`].
fn counterpart(home: &str) -> &'static str {
    let [first, second] = PAIR;
    if home == first {
        second
    } else {
        first
    }
}

/// The `DomainReplicaDefinition` member of a response.
fn definition(body: &Value) -> Value {
    body.get("DomainReplicaDefinition")
        .cloned()
        .unwrap_or(Value::Null)
}

/// One member of a definition.
fn member(body: &Value, name: &str) -> Value {
    definition(body).get(name).cloned().unwrap_or(Value::Null)
}

/// The definitions one listing reports, in the order it reported them.
fn listed(body: &Value) -> Vec<Value> {
    body.get("DomainReplicaDefinitions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// A timestamp member as epoch seconds, or `None` when the member is not a number.
fn seconds(definition: &Value, name: &str) -> Option<i64> {
    definition.get(name).and_then(Value::as_i64)
}

/// RULE: a create persists the replica Region, the key and the dead letter queue the request
/// named and answers from the record it stored, so the reader and the listing report that
/// same definition and reading changes nothing.
#[tokio::test]
async fn a_created_replica_definition_reads_back_as_it_was_stored() {
    let emulator = Emulator::new();

    // The longest `KmsKey` the model admits: its `@length(max: 255)`, as a key ARN padded to
    // that length.
    let longest_key = format!("arn:aws:kms:us-west-2:000000000000:key/{}", "k".repeat(216));
    assert_eq!(
        longest_key.len(),
        255,
        "the longest KmsKey row must be the modelled maximum, got {}",
        longest_key.len()
    );

    // The rows differ along what the rule generalises over: the Region the call is signed for
    // (both directions of the supported pair), the form of the key, and whether the request
    // configures a dead letter queue at all.
    let rows: Vec<(&str, &str, &str, Option<&str>)> = vec![
        (
            "a key ARN and a queue, replicating west",
            PAIR[0],
            "arn:aws:kms:us-west-2:000000000000:key/1234abcd-12ab-34cd-56ef-1234567890ab",
            Some("https://sqs.us-west-2.amazonaws.com/000000000000/profile-errors"),
        ),
        (
            "a key alias ARN and no queue, replicating east",
            PAIR[1],
            "arn:aws:kms:us-east-1:000000000000:alias/customer-profiles",
            None,
        ),
        (
            "an empty string for the queue, which configures none",
            PAIR[0],
            "arn:aws:kms:us-west-2:210987654321:key/abcd1234-12ab-34cd-56ef-1234567890ab",
            Some(""),
        ),
        (
            "the longest key the model admits",
            PAIR[1],
            longest_key.as_str(),
            Some("https://sqs.us-east-1.amazonaws.com/210987654321/dlq"),
        ),
    ];

    for (index, (case, home, kms_key, queue)) in rows.iter().enumerate() {
        let domain = format!("replicadom{index}");
        emulator.create_domain(home, &domain).await;

        let replica = counterpart(home);
        let mut request = json!({ "Region": replica, "KmsKey": kms_key });
        if let Some(url) = queue {
            request["DeadLetterQueueUrl"] = json!(url);
        }

        let (status, created) = emulator.create_definition(home, &domain, request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateDomainReplicaDefinition 200, got {status} {created:?}"
        );

        // The queue is reported only when one is configured: an empty string removes it, so
        // it reads back as no queue at all.
        let expected_queue = match queue {
            Some(url) if !url.is_empty() => json!(url),
            _ => Value::Null,
        };
        for (name, expected) in [
            ("Region", json!(replica)),
            ("KmsKey", json!(kms_key)),
            ("DeadLetterQueueUrl", expected_queue.clone()),
        ] {
            assert_eq!(
                member(&created, name),
                expected,
                "case {case:?}: expected {name} = {expected:?}, got {:?}",
                member(&created, name)
            );
        }
        let created_definition = definition(&created);
        let created_at = seconds(&created_definition, "CreatedAt");
        let last_updated_at = seconds(&created_definition, "LastUpdatedAt");
        assert!(
            created_at.is_some() && created_at == last_updated_at,
            "case {case:?}: a definition nothing has edited reports one instant for both \
             timestamps, got CreatedAt {created_at:?} and LastUpdatedAt {last_updated_at:?}"
        );

        // The reader serves that same record.
        let (status, read) = emulator.get_definition(home, &domain, replica).await;
        assert_eq!(
            (status, definition(&read)),
            (200, created_definition.clone()),
            "case {case:?}: expected the reader to report the stored definition \
             {created_definition:?}, got {status} {read:?}"
        );

        // A read reports, so a second one answers exactly the same.
        let (status, again) = emulator.get_definition(home, &domain, replica).await;
        assert_eq!(
            (status, &again),
            (200, &read),
            "case {case:?}: a read must not change what a later caller sees"
        );

        // The listing reports the one definition the domain holds, as the reader serves it,
        // whatever the page size, and there is no further page.
        for page_size in [None, Some(1), Some(100)] {
            let (status, page) = emulator.list_definitions(home, &domain, page_size).await;
            assert_eq!(
                (status, listed(&page)),
                (200, vec![created_definition.clone()]),
                "case {case:?}: expected the listing at max-results {page_size:?} to report \
                 the stored definition, got {status} {page:?}"
            );
            assert_eq!(
                page.get("NextToken"),
                None,
                "case {case:?}: expected no NextToken at max-results {page_size:?}, got {:?}",
                page.get("NextToken")
            );
        }
    }
}

/// RULE: the replica Region is the OTHER Region of the pair replication is supported between,
/// so a request naming any other Region — the domain's own included — is refused
/// `BadRequestException` (400) and persists nothing, and a domain outside that pair
/// replicates nowhere.
#[tokio::test]
async fn the_replica_region_must_be_the_other_region_of_the_supported_pair() {
    let emulator = Emulator::new();
    let [first, second] = PAIR;

    // The rows span the Region pair in both directions, each Region of it naming itself, a
    // Region outside the pair as the replica, and a domain whose own Region is outside the
    // pair (whatever it names as the replica).
    let rows: Vec<(&str, &str, &str, bool)> = vec![
        ("one Region of the pair replicating to the other", first, second, true),
        ("the other direction of the same pair", second, first, true),
        ("a Region naming itself", first, first, false),
        ("the other Region naming itself", second, second, false),
        ("a replica Region outside the pair", first, "eu-west-1", false),
        ("a far replica Region outside the pair", second, "ap-southeast-2", false),
        ("a domain outside the pair, naming a Region in it", "eu-west-1", first, false),
        ("a domain outside the pair, naming the other", "eu-central-1", second, false),
    ];

    for (index, (case, home, requested, admitted)) in rows.iter().enumerate() {
        let domain = format!("regionrule{index}");
        emulator.create_domain(home, &domain).await;

        let (status, body) = emulator
            .create_definition(
                home,
                &domain,
                json!({
                    "Region": requested,
                    "KmsKey": "arn:aws:kms:us-east-1:000000000000:key/replica",
                }),
            )
            .await;

        if *admitted {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the counterpart Region to be admitted, got {status} \
                 {body:?}"
            );
            assert_eq!(
                member(&body, "Region"),
                json!(requested),
                "case {case:?}: expected Region {requested:?}, got {:?}",
                member(&body, "Region")
            );
            continue;
        }

        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for a Region that is not the counterpart, got \
             {status} {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "BadRequestException",
            "case {case:?}: expected BadRequestException, got {body:?}"
        );
        // A domain inside the pair is told which Region it may replicate to; a domain outside
        // it is told the pair replication is supported between.
        let expected = if *home == first || *home == second {
            format!(
                "Region {requested} is not a valid replica Region for a domain in Region \
                 {home}: the replica Region must be {}",
                counterpart(home)
            )
        } else {
            format!(
                "Replication is supported only between {first} and {second}, so a domain in \
                 Region {home} cannot be replicated"
            )
        };
        assert_eq!(
            error_message(&body),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            error_message(&body)
        );

        // The refused create persisted nothing: neither the Region it named nor the
        // counterpart is readable, and the domain lists no definition.
        for region in [*requested, counterpart(home)] {
            let (status, read) = emulator.get_definition(home, &domain, region).await;
            assert_eq!(
                status, 404,
                "case {case:?}: expected the refused create to persist nothing for {region}, \
                 got {status} {read:?}"
            );
        }
        let (status, page) = emulator.list_definitions(home, &domain, None).await;
        assert_eq!(
            (status, listed(&page)),
            (200, Vec::new()),
            "case {case:?}: expected the domain to list no definition, got {status} {page:?}"
        );
    }
}

/// RULE: a domain holds at most one replica definition, so a second create is refused
/// `ConflictException` (409) naming the definition already held, and leaves it untouched.
#[tokio::test]
async fn a_domain_holds_at_most_one_replica_definition() {
    let emulator = Emulator::new();

    // The rows differ along what the loser asks for: another key, another queue, and exactly
    // what the winner stored.
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a loser naming another key",
            PAIR[0],
            json!({ "KmsKey": "arn:aws:kms:us-west-2:000000000000:key/loser" }),
        ),
        (
            "a loser naming another queue",
            PAIR[1],
            json!({
                "KmsKey": "arn:aws:kms:us-east-1:000000000000:key/loser",
                "DeadLetterQueueUrl": "https://sqs.us-east-1.amazonaws.com/000000000000/loser",
            }),
        ),
        (
            "a loser repeating the winner's request",
            PAIR[0],
            json!({ "KmsKey": "arn:aws:kms:us-west-2:000000000000:key/winner" }),
        ),
    ];

    for (index, (case, home, loser)) in rows.iter().enumerate() {
        let domain = format!("conflictreplica{index}");
        emulator.create_domain(home, &domain).await;
        let replica = counterpart(home);

        let (status, created) = emulator
            .create_definition(
                home,
                &domain,
                json!({
                    "Region": replica,
                    "KmsKey": "arn:aws:kms:us-west-2:000000000000:key/winner",
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the first create to win, got {status} {created:?}"
        );

        let mut request = loser.clone();
        request["Region"] = json!(replica);
        let (status, refused) = emulator.create_definition(home, &domain, request).await;
        assert_eq!(
            status, 409,
            "case {case:?}: expected HTTP 409 for a domain that already holds one, got {status} \
             {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            "ConflictException",
            "case {case:?}: expected ConflictException, got {refused:?}"
        );
        let expected = format!("A replica definition already exists for domain {domain}");
        assert_eq!(
            error_message(&refused),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            error_message(&refused)
        );
        // The conflict names the resource it conflicted with: the definition already held,
        // identified by its replica Region.
        assert_eq!(
            refused.get("ResourceId").and_then(Value::as_str),
            Some(replica),
            "case {case:?}: expected ResourceId {replica:?}, got {:?}",
            refused.get("ResourceId")
        );
        assert_eq!(
            refused.get("ResourceType").and_then(Value::as_str),
            Some("DomainReplicaDefinition"),
            "case {case:?}: expected ResourceType DomainReplicaDefinition, got {:?}",
            refused.get("ResourceType")
        );

        // The refused create changed nothing: the winner's definition still reads back.
        let (status, read) = emulator.get_definition(home, &domain, replica).await;
        assert_eq!(
            (status, definition(&read)),
            (200, definition(&created)),
            "case {case:?}: the refused create must leave the winner's definition \
             ({:?}), got {status} {read:?}",
            definition(&created)
        );
    }
}

/// RULE: a replica definition can be created only for a domain that contains no profiles, so
/// a domain holding customer data is refused `BadRequestException` (400) and persists nothing.
#[tokio::test]
async fn a_domain_that_holds_profiles_cannot_be_replicated() {
    let emulator = Emulator::new();

    // The rows differ along the profiles the domain holds: one, and more than one written
    // with different attributes.
    let rows: Vec<(&str, &str, Vec<Value>)> = vec![
        (
            "a domain holding one profile",
            PAIR[0],
            vec![json!({ "FirstName": "Ada", "LastName": "Lovelace" })],
        ),
        (
            "a domain holding several profiles",
            PAIR[1],
            vec![
                json!({ "EmailAddress": "ada@example.com" }),
                json!({ "PhoneNumber": "+15550100" }),
                json!({ "AccountNumber": "A-1" }),
            ],
        ),
    ];

    for (index, (case, home, profiles)) in rows.iter().enumerate() {
        let domain = format!("profiledreplica{index}");
        emulator.create_domain(home, &domain).await;
        for profile in profiles {
            emulator.create_profile(home, &domain, profile.clone()).await;
        }
        let replica = counterpart(home);

        let (status, refused) = emulator
            .create_definition(
                home,
                &domain,
                json!({
                    "Region": replica,
                    "KmsKey": "arn:aws:kms:us-west-2:000000000000:key/replica",
                }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for a domain that holds profiles, got {status} \
             {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            "BadRequestException",
            "case {case:?}: expected BadRequestException, got {refused:?}"
        );
        let expected = format!(
            "A replica definition cannot be created for domain {domain} because it contains \
             profiles"
        );
        assert_eq!(
            error_message(&refused),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            error_message(&refused)
        );

        let (status, read) = emulator.get_definition(home, &domain, replica).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected the refused create to persist nothing, got {status} \
             {read:?}"
        );
    }
}

/// RULE: an update replaces only the dead letter queue — an empty string removing it — moves
/// `LastUpdatedAt` forward and leaves `Region`, `KmsKey` and `CreatedAt` exactly as the create
/// stored them, so the reader reports the edited record.
#[tokio::test]
async fn an_update_changes_only_the_dead_letter_queue() {
    let emulator = Emulator::new();

    // The rows differ along the queue a create started from and the sequence of values the
    // updates ask for: another queue, the same one again, and the empty string that removes
    // it.
    let rows: Vec<(&str, &str, Option<&str>, Vec<&str>)> = vec![
        (
            "a definition created with a queue, edited and then cleared",
            PAIR[0],
            Some("https://sqs.us-west-2.amazonaws.com/000000000000/first"),
            vec![
                "https://sqs.us-west-2.amazonaws.com/000000000000/second",
                "https://sqs.us-west-2.amazonaws.com/000000000000/second",
                "",
            ],
        ),
        (
            "a definition created with no queue, given one and cleared again",
            PAIR[1],
            None,
            vec![
                "https://sqs.us-east-1.amazonaws.com/210987654321/added",
                "",
                "https://sqs.us-east-1.amazonaws.com/210987654321/added-again",
            ],
        ),
    ];

    for (index, (case, home, initial_queue, edits)) in rows.iter().enumerate() {
        let domain = format!("updatereplica{index}");
        emulator.create_domain(home, &domain).await;
        let replica = counterpart(home);
        let kms_key = "arn:aws:kms:us-west-2:000000000000:key/immutable";

        let mut request = json!({ "Region": replica, "KmsKey": kms_key });
        if let Some(url) = initial_queue {
            request["DeadLetterQueueUrl"] = json!(url);
        }
        let (status, created) = emulator.create_definition(home, &domain, request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateDomainReplicaDefinition 200, got {status} {created:?}"
        );
        let created_definition = definition(&created);
        let created_at = seconds(&created_definition, "CreatedAt");
        let mut previous_update = seconds(&created_definition, "LastUpdatedAt");

        for url in edits {
            let (status, updated) = emulator
                .update_definition(home, &domain, replica, json!({ "DeadLetterQueueUrl": url }))
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected UpdateDomainReplicaDefinition 200 for {url:?}, got \
                 {status} {updated:?}"
            );

            // Only the queue changed: an empty string asks for no queue at all.
            let expected_queue = if url.is_empty() {
                Value::Null
            } else {
                json!(url)
            };
            assert_eq!(
                member(&updated, "DeadLetterQueueUrl"),
                expected_queue,
                "case {case:?}: expected DeadLetterQueueUrl {expected_queue:?} after an update \
                 to {url:?}, got {:?}",
                member(&updated, "DeadLetterQueueUrl")
            );
            for (name, expected) in [("Region", json!(replica)), ("KmsKey", json!(kms_key))] {
                assert_eq!(
                    member(&updated, name),
                    expected,
                    "case {case:?}: an update must not change {name} ({expected:?}), got {:?}",
                    member(&updated, name)
                );
            }
            let updated_definition = definition(&updated);
            assert_eq!(
                seconds(&updated_definition, "CreatedAt"),
                created_at,
                "case {case:?}: an update must not move CreatedAt ({created_at:?}), got {:?}",
                seconds(&updated_definition, "CreatedAt")
            );
            let last_updated_at = seconds(&updated_definition, "LastUpdatedAt");
            assert!(
                last_updated_at > previous_update,
                "case {case:?}: expected LastUpdatedAt past {previous_update:?} after an update \
                 to {url:?}, got {last_updated_at:?}"
            );
            previous_update = last_updated_at;

            // The reader serves the edited record, and the listing reports the same one.
            let (status, read) = emulator.get_definition(home, &domain, replica).await;
            assert_eq!(
                (status, definition(&read)),
                (200, updated_definition.clone()),
                "case {case:?}: expected the reader to report the edited definition \
                 {updated_definition:?}, got {status} {read:?}"
            );
            let (status, page) = emulator.list_definitions(home, &domain, None).await;
            assert_eq!(
                (status, listed(&page)),
                (200, vec![updated_definition.clone()]),
                "case {case:?}: expected the listing to report the edited definition, got \
                 {status} {page:?}"
            );
        }
    }
}

/// RULE: a reference to a resource that is not stored is `ResourceNotFoundException` (404),
/// worded for the resource that is missing — the domain, or the replica definition of it —
/// and a domain is reached only through the Region it was created in, so a definition goes
/// with the domain that holds it.
#[tokio::test]
async fn an_absent_domain_or_replica_definition_is_not_found() {
    let emulator = Emulator::new();
    let home = PAIR[0];
    let replica = counterpart(home);
    emulator.create_domain(home, "replicahere").await;

    let request = json!({
        "Region": replica,
        "KmsKey": "arn:aws:kms:us-west-2:000000000000:key/anything",
    });

    // One row per way the domain is out of reach: never created, named in another case, and
    // created in a Region this request is not signed for.
    let rows: Vec<(&str, &str, &str)> = vec![
        ("a domain that was never created", home, "replicanowhere"),
        ("a domain whose name differs in case", home, "ReplicaHere"),
        ("a domain of another Region", replica, "replicahere"),
    ];

    for (case, signed_for, domain) in &rows {
        for (operation, (status, refused)) in [
            (
                "CreateDomainReplicaDefinition",
                emulator
                    .create_definition(signed_for, domain, request.clone())
                    .await,
            ),
            (
                "GetDomainReplicaDefinition",
                emulator.get_definition(signed_for, domain, replica).await,
            ),
            (
                "ListDomainReplicaDefinitions",
                emulator.list_definitions(signed_for, domain, None).await,
            ),
            (
                "UpdateDomainReplicaDefinition",
                emulator
                    .update_definition(
                        signed_for,
                        domain,
                        replica,
                        json!({ "DeadLetterQueueUrl": "" }),
                    )
                    .await,
            ),
        ] {
            assert_eq!(
                status, 404,
                "case {case:?}: expected {operation} 404, got {status} {refused:?}"
            );
            assert_eq!(
                error_code(&refused),
                "ResourceNotFoundException",
                "case {case:?}: expected ResourceNotFoundException from {operation}, got \
                 {refused:?}"
            );
            let expected = format!("Domain {domain} is not found");
            assert_eq!(
                error_message(&refused),
                expected,
                "case {case:?}: expected {expected:?} from {operation}, got {:?}",
                error_message(&refused)
            );
        }
    }

    // The domain exists and holds no definition: the listing reports none rather than
    // refusing, and the operations that address one by Region name the definition.
    let (status, page) = emulator.list_definitions(home, "replicahere", None).await;
    assert_eq!(
        (status, listed(&page)),
        (200, Vec::new()),
        "case \"a domain holding no definition\": expected an empty listing, got {status} \
         {page:?}"
    );
    for (case, region) in [
        ("the counterpart Region, before any create", replica),
        ("a Region nothing was ever created for", "eu-west-1"),
    ] {
        for (operation, (status, refused)) in [
            (
                "GetDomainReplicaDefinition",
                emulator.get_definition(home, "replicahere", region).await,
            ),
            (
                "UpdateDomainReplicaDefinition",
                emulator
                    .update_definition(
                        home,
                        "replicahere",
                        region,
                        json!({ "DeadLetterQueueUrl": "" }),
                    )
                    .await,
            ),
        ] {
            assert_eq!(
                status, 404,
                "case {case:?}: expected {operation} 404, got {status} {refused:?}"
            );
            let expected =
                format!("DomainReplicaDefinition with Region {region} not found for domain \
                         replicahere");
            assert_eq!(
                error_message(&refused),
                expected,
                "case {case:?}: expected {expected:?} from {operation}, got {:?}",
                error_message(&refused)
            );
        }
    }

    // A definition is a resource OF its domain, so deleting the domain takes it with it.
    let (status, created) = emulator
        .create_definition(home, "replicahere", request.clone())
        .await;
    assert_eq!(
        status, 200,
        "case \"the stored definition\": expected 200, got {status} {created:?}"
    );
    let (status, deleted) = emulator
        .send(home, "DELETE", "/domains/replicahere", None)
        .await;
    assert_eq!(
        status, 200,
        "case \"DeleteDomain\": expected 200, got {status} {deleted:?}"
    );
    let (status, read) = emulator.get_definition(home, "replicahere", replica).await;
    assert_eq!(
        status, 404,
        "case \"a definition of a deleted domain\": expected 404, got {status} {read:?}"
    );
    assert_eq!(
        error_message(&read),
        "Domain replicahere is not found",
        "case \"a definition of a deleted domain\": expected the domain's own absence, got {:?}",
        error_message(&read)
    );
}
