// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the ALIAS a trust anchor, a profile and a certificate
//! revocation list may carry, for the three forms a request may ADDRESS one of them by, and
//! for the two other settings the current model adds: a profile's trusted-identity-propagation
//! configuration and a trust anchor's CRL-distribution-point revocation flag.
//!
//! Every request goes through the real `MultiServiceRouter` — the same dispatch the emulator
//! binary uses — so routing, restJson1 (de)serialization, boundary constraint validation and
//! the handler all run exactly as they do in production.
//!
//! The rules under test, each applied to a TABLE of requests rather than to one recorded
//! call:
//!
//! 1. A write that names an alias attaches it to the resource and publishes the alias ARN
//!    `arn:<partition>:rolesanywhere:<region>:<account>:alias/<resource>/<alias-name>`; a
//!    write that names none, or names the empty string, leaves the resource without one
//!    ("If you omit this parameter or specify an empty string, the resource is created
//!    without an alias", `smithy_query(query="doc", shape="CreateProfileRequest",
//!    member="aliasName")`).
//! 2. A request addresses a resource by its id, by its ARN or by its alias ARN, and all
//!    three reach the same resource ("The profile to act on. You can specify one of the
//!    following: The profile ID. The profile ARN. The alias ARN of the profile.",
//!    `smithy_query(query="shape", shape="ScalarProfileRequest")`). An alias ARN resolves to
//!    whatever holds the alias NOW, so moving the alias moves the ARN with it and removing it
//!    leaves the ARN naming nothing.
//! 3. An update sets, changes, removes or keeps the alias, and reports the alias it displaced
//!    in `previousAliasName` only where it changed or removed one ("IAM Roles Anywhere returns
//!    this value only in the response to an update request that changed or removed an existing
//!    alias. It isn't returned when the alias was unchanged, when the resource had no alias
//!    before the request, or by other operations.",
//!    `smithy_query(query="doc", shape="ProfileDetail", member="previousAliasName")`).
//! 4. An alias name is unique among the resources of its own type, and a name outside the
//!    published form — or one beginning with the reserved prefix — is refused with a
//!    `ValidationException`, storing nothing ("The alias name must be unique among resources
//!    of the same type in your account and Region. If another resource of the same type
//!    already has the alias, the request fails with a `ValidationException`. An invalid or
//!    reserved alias name also causes a `ValidationException`.").
//! 5. A profile's `tipConfiguration` is stored as submitted and replaced whole by an update
//!    that carries one ("The settings that you specify replace the current settings, and a
//!    field that you omit returns to its default. If you omit this parameter, the TIP settings
//!    don't change.", `smithy_query(query="doc", shape="UpdateProfileRequest",
//!    member="tipConfiguration")`), and a profile created without one holds none.
//! 6. A trust anchor's `crlDpRevocationEnabled` is the request's own choice ("Specifies
//!    whether the trust anchor checks certificate revocation status against CRL distribution
//!    points", `smithy_query(query="shape", shape="TrustAnchorDetail")`), and an anchor created
//!    without it checks none.
//!
//! The harness below is local to this suite, as in each sibling suite.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// A PEM bundle holding one real certificate authority, shared with the sibling suites:
/// `CreateTrustAnchor` refuses certificate data it cannot read as PEM X.509 certificates.
const CERTIFICATE_BUNDLE_PEM: &str = include_str!("../data/certificate_authority_a.pem");

/// A placeholder CRL in PEM form; `ImportCrlRequest$crlData` is an opaque `Blob`.
const CRL_PEM: &str = "-----BEGIN X509 CRL-----\nZW11bGF0ZWQtdGVzdC1jcmw=\n-----END X509 CRL-----\n";

/// The Region this suite signs for.
const REGION: &str = "us-west-2";

/// The account every emulated ARN carries (`engine::emulator_account_id`).
const ACCOUNT: &str = "000000000000";

/// The most characters an alias name carries: `AliasName` is `@length(0, 256)`
/// (`smithy_query(query="shape", shape="AliasName")`).
const MAX_ALIAS_NAME_LENGTH: usize = 256;

/// One HTTP answer: the status, the parsed JSON body and the wire error code.
#[derive(Debug)]
struct Answer {
    status: u16,
    body: Value,
    error_code: String,
}

impl Answer {
    /// The detail member of a successful answer, by the name the response carries it under.
    fn detail(&self, case: &str, member: &str) -> Value {
        self.body
            .get(member)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected a {member} member, got {self:?}"))
    }

    fn message(&self) -> Option<&str> {
        self.body.get("message").and_then(Value::as_str)
    }
}

/// A client over one emulator: one engine, one mounted service, so every request in a test
/// observes the state the previous one wrote.
struct Client {
    router: MultiServiceRouter,
}

impl Client {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_rolesanywhere_rolesanywhere::EmulatedService::new(engine),
        );
        Self { router }
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> Answer {
        let payload = body
            .map(|value| bytes::Bytes::from(serde_json::to_vec(&value).expect("serialize body")))
            .unwrap_or_default();
        let request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            // The SigV4 credential scope is how the router resolves the service and how the
            // handler learns the request's Region.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/rolesanywhere/aws4_request, \
                     SignedHeaders=host, Signature=deadbeef"
                ),
            )
            .body(payload)
            .expect("build request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let header_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .rsplit(['#', '/'])
            .next()
            .unwrap_or_default()
            .to_string();
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        let error_code = if header_code.is_empty() {
            body.get("__type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .rsplit(['#', '/'])
                .next()
                .unwrap_or_default()
                .to_string()
        } else {
            header_code
        };
        Answer {
            status,
            body,
            error_code,
        }
    }
}

/// One kind of resource that carries an alias: where it is created, how it is read and
/// updated, and what its detail and its id are called on the wire.
struct Kind {
    label: &'static str,
    /// The resource segment this kind's ARNs carry, which its alias ARN carries after
    /// `alias/`.
    arn_segment: &'static str,
    /// The response member the detail arrives in.
    detail: &'static str,
    /// The detail member holding the resource's own id.
    id_member: &'static str,
    /// The collection the create posts to.
    create_uri: &'static str,
    /// The single-resource path, with `{}` where the identifier goes.
    resource_uri: &'static str,
}

/// Every kind of resource an alias can be attached to.
fn kinds() -> [Kind; 3] {
    [
        Kind {
            label: "profile",
            arn_segment: "profile",
            detail: "profile",
            id_member: "profileId",
            create_uri: "/profiles",
            resource_uri: "/profile/{}",
        },
        Kind {
            label: "trust anchor",
            arn_segment: "trust-anchor",
            detail: "trustAnchor",
            id_member: "trustAnchorId",
            create_uri: "/trustanchors",
            resource_uri: "/trustanchor/{}",
        },
        Kind {
            label: "certificate revocation list",
            arn_segment: "crl",
            detail: "crl",
            id_member: "crlId",
            create_uri: "/crls",
            resource_uri: "/crl/{}",
        },
    ]
}

impl Kind {
    /// The body that creates one resource of this kind, named `name`, carrying `alias` when
    /// the row names one. A CRL also needs the trust anchor it revokes for.
    fn create_body(&self, name: &str, alias: Option<&str>, trust_anchor_arn: &str) -> Value {
        let mut body = match self.arn_segment {
            "profile" => json!({
                "name": name,
                "roleArns": [format!("arn:aws:iam::{ACCOUNT}:role/{name}")],
            }),
            "trust-anchor" => json!({
                "name": name,
                "source": {
                    "sourceType": "CERTIFICATE_BUNDLE",
                    "sourceData": {"x509CertificateData": CERTIFICATE_BUNDLE_PEM},
                },
            }),
            _ => json!({
                "name": name,
                "crlData": aws_smithy_types::base64::encode(CRL_PEM.as_bytes()),
                "trustAnchorArn": trust_anchor_arn,
            }),
        };
        if let Some(alias) = alias {
            body["aliasName"] = json!(alias);
        }
        body
    }

    /// The single-resource path addressing `identifier`, percent-encoded: an ARN carries
    /// `/` and `:`, which a path label escapes rather than splits on.
    fn resource_path(&self, identifier: &str) -> String {
        self.resource_uri.replace("{}", &path_escaped(identifier))
    }

    /// The alias ARN an alias of this kind publishes.
    fn alias_arn(&self, alias: &str) -> String {
        format!(
            "arn:aws:rolesanywhere:{REGION}:{ACCOUNT}:alias/{}/{alias}",
            self.arn_segment
        )
    }
}

/// `identifier` as a single path segment: the two characters an ARN carries that a path
/// would otherwise be split on are percent-encoded, exactly as an SDK encodes a label.
fn path_escaped(identifier: &str) -> String {
    identifier.replace('%', "%25").replace('/', "%2F")
}

/// Create a trust anchor the CRL rows can revoke for, and answer its ARN.
async fn revocation_target(client: &Client, name: &str) -> String {
    let answer = client
        .send(
            "POST",
            "/trustanchors",
            Some(json!({
                "name": name,
                "source": {
                    "sourceType": "CERTIFICATE_BUNDLE",
                    "sourceData": {"x509CertificateData": CERTIFICATE_BUNDLE_PEM},
                },
            })),
        )
        .await;
    assert_eq!(
        answer.status, 201,
        "the CRL rows need a trust anchor to revoke for, got {answer:?}"
    );
    answer
        .detail("revocation target", "trustAnchor")
        .get("trustAnchorArn")
        .and_then(Value::as_str)
        .expect("a created trust anchor reports its ARN")
        .to_string()
}

/// The string value of one member of a detail, or `None` when the detail omits it.
fn member(detail: &Value, name: &str) -> Option<String> {
    detail
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Rule 1: an alias a write names is attached, published as the alias ARN, and read back —
/// whatever the kind of resource and however the alias is spelled.
#[tokio::test]
async fn an_alias_a_write_names_is_attached_published_and_read_back() {
    let client = Client::new();
    let trust_anchor_arn = revocation_target(&client, "alias-target").await;
    // The rows differ along what the rule generalises over: the kind of resource the alias
    // is attached to, and the SPELLING of the alias — the shortest a name can be, one
    // carrying each admitted character class, one with a slash between two characters, and
    // one at the published length bound.
    let aliases = [
        ("single-letter", "a".to_string()),
        ("every-character-class", "Alias_9-name".to_string()),
        ("slash-separated", "team/east/primary".to_string()),
        (
            "at-the-length-bound",
            format!("A{}", "b".repeat(MAX_ALIAS_NAME_LENGTH - 1)),
        ),
    ];

    for kind in kinds() {
        for (spelling, alias) in &aliases {
            let case = format!("{} aliased by a {spelling} name", kind.label);
            let created = client
                .send(
                    "POST",
                    kind.create_uri,
                    Some(kind.create_body(
                        &format!("alias-{spelling}"),
                        Some(alias),
                        &trust_anchor_arn,
                    )),
                )
                .await;
            assert_eq!(
                created.status, 201,
                "case {case:?}: a create naming an alias must be served, got {created:?}"
            );
            let detail = created.detail(&case, kind.detail);
            assert_eq!(
                member(&detail, "aliasName").as_deref(),
                Some(alias.as_str()),
                "case {case:?}: expected aliasName {alias:?}, got {detail:?}"
            );
            assert_eq!(
                member(&detail, "aliasArn"),
                Some(kind.alias_arn(alias)),
                "case {case:?}: expected aliasArn {:?}, got {detail:?}",
                kind.alias_arn(alias)
            );
            assert_eq!(
                member(&detail, "previousAliasName"),
                None,
                "case {case:?}: a create displaces no alias, so it reports none, got {detail:?}"
            );

            // And the alias is state the resource HOLDS: a later read answers with it.
            let id = member(&detail, kind.id_member).expect("a created resource reports its id");
            let read = client.send("GET", &kind.resource_path(&id), None).await;
            assert_eq!(
                read.status, 200,
                "case {case:?}: the created resource must read back, got {read:?}"
            );
            let read_detail = read.detail(&case, kind.detail);
            assert_eq!(
                (
                    member(&read_detail, "aliasName"),
                    member(&read_detail, "aliasArn"),
                    member(&read_detail, "previousAliasName"),
                ),
                (
                    Some(alias.clone()),
                    Some(kind.alias_arn(alias)),
                    None
                ),
                "case {case:?}: a read reports the alias and its ARN and no previous alias, \
                 got {read_detail:?}"
            );
        }
    }
}

/// Rule 1, the other half: a write that names no alias — or names the empty string — leaves
/// the resource without one, and reports neither member.
#[tokio::test]
async fn a_write_that_names_no_alias_leaves_the_resource_without_one() {
    let client = Client::new();
    let trust_anchor_arn = revocation_target(&client, "unaliased-target").await;
    // The rows differ along the two ways a request says "no alias": the member absent, and
    // the member present but empty.
    for kind in kinds() {
        for (spelling, alias) in [("omitted", None), ("empty", Some(""))] {
            let case = format!("{} created with an {spelling} alias", kind.label);
            let created = client
                .send(
                    "POST",
                    kind.create_uri,
                    Some(kind.create_body(
                        &format!("unaliased-{spelling}"),
                        alias,
                        &trust_anchor_arn,
                    )),
                )
                .await;
            assert_eq!(
                created.status, 201,
                "case {case:?}: a create without an alias must be served, got {created:?}"
            );
            let detail = created.detail(&case, kind.detail);
            let id = member(&detail, kind.id_member).expect("a created resource reports its id");
            let read = client.send("GET", &kind.resource_path(&id), None).await;
            let read_detail = read.detail(&case, kind.detail);
            for holder in [("the create", &detail), ("the read", &read_detail)] {
                let (which, reported) = holder;
                assert_eq!(
                    (
                        member(reported, "aliasName"),
                        member(reported, "aliasArn"),
                        member(reported, "previousAliasName"),
                    ),
                    (None, None, None),
                    "case {case:?}: {which} must report no alias at all, got {reported:?}"
                );
            }
        }
    }
}

/// Rule 2: the id, the resource ARN and the alias ARN all address the same resource.
#[tokio::test]
async fn every_published_identifier_form_addresses_the_same_resource() {
    let client = Client::new();
    let trust_anchor_arn = revocation_target(&client, "addressing-target").await;
    for kind in kinds() {
        let case = format!("{} addressed three ways", kind.label);
        let created = client
            .send(
                "POST",
                kind.create_uri,
                Some(kind.create_body("addressed", Some("addressable"), &trust_anchor_arn)),
            )
            .await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: the fixture must be created, got {created:?}"
        );
        let detail = created.detail(&case, kind.detail);
        let id = member(&detail, kind.id_member).expect("a created resource reports its id");
        let resource_arn = member(&detail, &format!("{}Arn", arn_member_stem(kind.id_member)))
            .expect("a created resource reports its ARN");
        let alias_arn = member(&detail, "aliasArn").expect("an aliased resource reports its ARN");

        // The rows differ along the FORM the request addresses the resource by.
        for (form, identifier) in [
            ("the resource id", id.clone()),
            ("the resource ARN", resource_arn),
            ("the alias ARN", alias_arn.clone()),
        ] {
            let read = client
                .send("GET", &kind.resource_path(&identifier), None)
                .await;
            assert_eq!(
                read.status, 200,
                "case {case:?}: {form} must address the resource, got {read:?}"
            );
            assert_eq!(
                member(&read.detail(&case, kind.detail), kind.id_member),
                Some(id.clone()),
                "case {case:?}: {form} must reach the resource holding id {id:?}, got {read:?}"
            );
        }

        // An alias ARN names whatever holds the alias NOW: dropped from this resource, it
        // addresses nothing.
        let dropped = client
            .send(
                "PATCH",
                &kind.resource_path(&id),
                Some(json!({"aliasName": ""})),
            )
            .await;
        assert_eq!(
            dropped.status, 200,
            "case {case:?}: removing the alias must be served, got {dropped:?}"
        );
        let after_removal = client.send("GET", &kind.resource_path(&alias_arn), None).await;
        assert_eq!(
            (after_removal.status, after_removal.error_code.as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: an alias ARN nothing holds must address nothing, got \
             {after_removal:?}"
        );

        // And once released, the same alias may be attached to another resource of that
        // kind, which the alias ARN then addresses.
        let successor = client
            .send(
                "POST",
                kind.create_uri,
                Some(kind.create_body("successor", Some("addressable"), &trust_anchor_arn)),
            )
            .await;
        assert_eq!(
            successor.status, 201,
            "case {case:?}: a released alias must be attachable again, got {successor:?}"
        );
        let successor_id = member(&successor.detail(&case, kind.detail), kind.id_member)
            .expect("a created resource reports its id");
        let moved = client.send("GET", &kind.resource_path(&alias_arn), None).await;
        assert_eq!(
            member(&moved.detail(&case, kind.detail), kind.id_member),
            Some(successor_id),
            "case {case:?}: the alias ARN must address the resource holding the alias now, \
             got {moved:?}"
        );
    }
}

/// The detail member carrying a resource's own ARN, from the member carrying its id:
/// `profileId` -> `profileArn`.
fn arn_member_stem(id_member: &str) -> &str {
    id_member.strip_suffix("Id").unwrap_or(id_member)
}

/// One move of an alias: what the request submits (`None` for a request that omits the
/// member), the alias the resource holds afterwards, and the previous alias the answer may
/// name.
type AliasMove = (
    &'static str,
    Option<&'static str>,
    Option<&'static str>,
    Option<&'static str>,
);

/// Rule 3: an update sets, changes, keeps or removes the alias, and names the alias it
/// displaced only where it changed or removed one.
#[tokio::test]
async fn an_update_reports_the_alias_it_displaced_and_nothing_else_does() {
    let client = Client::new();
    let trust_anchor_arn = revocation_target(&client, "update-target").await;
    for kind in kinds() {
        let case = format!("{} whose alias is updated", kind.label);
        let created = client
            .send(
                "POST",
                kind.create_uri,
                Some(kind.create_body("updatable", None, &trust_anchor_arn)),
            )
            .await;
        let id = member(&created.detail(&case, kind.detail), kind.id_member)
            .expect("a created resource reports its id");

        // The rows walk one resource through every move the member admits, each stating the
        // alias afterwards and the previous alias the answer may name.
        let moves: [AliasMove; 5] = [
            ("set on a resource with no alias", Some("first"), Some("first"), None),
            ("changed to another name", Some("second"), Some("second"), Some("first")),
            ("re-sent unchanged", Some("second"), Some("second"), None),
            ("omitted", None, Some("second"), None),
            ("removed with an empty name", Some(""), None, Some("second")),
        ];
        for (label, submitted, held, previous) in moves {
            let body = match submitted {
                Some(alias) => json!({"aliasName": alias}),
                None => json!({"name": "updatable"}),
            };
            let updated = client
                .send("PATCH", &kind.resource_path(&id), Some(body))
                .await;
            assert_eq!(
                updated.status, 200,
                "case {case:?} / {label:?}: the update must be served, got {updated:?}"
            );
            let detail = updated.detail(&case, kind.detail);
            assert_eq!(
                (
                    member(&detail, "aliasName").as_deref(),
                    member(&detail, "aliasArn"),
                    member(&detail, "previousAliasName").as_deref(),
                ),
                (held, held.map(|alias| kind.alias_arn(alias)), previous),
                "case {case:?} / {label:?}: expected alias {held:?} and previous alias \
                 {previous:?}, got {detail:?}"
            );

            // No other operation reports a previous alias, whatever the update just did.
            let read = client.send("GET", &kind.resource_path(&id), None).await;
            let read_detail = read.detail(&case, kind.detail);
            assert_eq!(
                (
                    member(&read_detail, "aliasName").as_deref(),
                    member(&read_detail, "previousAliasName"),
                ),
                (held, None),
                "case {case:?} / {label:?}: a read reports the alias held and no previous \
                 alias, got {read_detail:?}"
            );
        }
    }
}

/// Rule 4: one alias name belongs to at most one resource of its type, and to one of EVERY
/// type at once.
#[tokio::test]
async fn an_alias_name_is_unique_among_the_resources_of_its_own_type() {
    let client = Client::new();
    let trust_anchor_arn = revocation_target(&client, "unique-target").await;
    // One name, offered to every kind: each accepts it, because uniqueness is per type.
    let shared = "shared-alias";
    let mut holders: Vec<(&'static str, String)> = Vec::new();
    for kind in kinds() {
        let case = format!("{} taking the shared alias", kind.label);
        let created = client
            .send(
                "POST",
                kind.create_uri,
                Some(kind.create_body("unique-holder", Some(shared), &trust_anchor_arn)),
            )
            .await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: an alias held by another TYPE must not collide, got {created:?}"
        );
        let detail = created.detail(&case, kind.detail);
        holders.push((
            kind.label,
            member(&detail, kind.id_member).expect("a created resource reports its id"),
        ));
    }

    // And a second resource of the SAME kind cannot take it, whether it asks at creation or
    // by an update.
    for (index, kind) in kinds().into_iter().enumerate() {
        let case = format!("{} colliding on the shared alias", kind.label);
        let collided = client
            .send(
                "POST",
                kind.create_uri,
                Some(kind.create_body("collider", Some(shared), &trust_anchor_arn)),
            )
            .await;
        assert_eq!(
            (collided.status, collided.error_code.as_str()),
            (400, "ValidationException"),
            "case {case:?}: a create claiming a held alias must be refused, got {collided:?}"
        );
        assert!(
            collided
                .message()
                .is_some_and(|message| message.contains(shared)),
            "case {case:?}: the refusal must name the alias it refused, got {:?}",
            collided.message()
        );

        let other = client
            .send(
                "POST",
                kind.create_uri,
                Some(kind.create_body("other", None, &trust_anchor_arn)),
            )
            .await;
        let other_id = member(&other.detail(&case, kind.detail), kind.id_member)
            .expect("a created resource reports its id");
        let claimed = client
            .send(
                "PATCH",
                &kind.resource_path(&other_id),
                Some(json!({"aliasName": shared})),
            )
            .await;
        assert_eq!(
            (claimed.status, claimed.error_code.as_str()),
            (400, "ValidationException"),
            "case {case:?}: an update claiming a held alias must be refused, got {claimed:?}"
        );

        // Neither refusal moved the alias: the first holder still carries it, and the
        // resource that asked for it still carries none.
        let (label, holder_id) = &holders[index];
        let holder = client
            .send("GET", &kind.resource_path(holder_id), None)
            .await;
        assert_eq!(
            member(&holder.detail(&case, kind.detail), "aliasName").as_deref(),
            Some(shared),
            "case {case:?}: the {label} holding the alias must keep it, got {holder:?}"
        );
        let asked = client.send("GET", &kind.resource_path(&other_id), None).await;
        assert_eq!(
            member(&asked.detail(&case, kind.detail), "aliasName"),
            None,
            "case {case:?}: a refused update must leave the resource without an alias, got \
             {asked:?}"
        );

        // Re-sending the alias the holder already carries is not a collision with itself.
        let unchanged = client
            .send(
                "PATCH",
                &kind.resource_path(holder_id),
                Some(json!({"aliasName": shared})),
            )
            .await;
        assert_eq!(
            unchanged.status, 200,
            "case {case:?}: a holder re-sending its own alias must be served, got {unchanged:?}"
        );
    }
}

/// Rule 4, the other half: a name outside the published form, or one beginning with the
/// reserved prefix, is refused and stores nothing.
#[tokio::test]
async fn an_alias_name_outside_the_published_form_is_refused() {
    let client = Client::new();
    // The rows differ along which part of the published form the name breaks: the opening
    // letter, the admitted character set, the slash placement, the reserved prefix (in three
    // spellings, because the prefix is reserved "in any combination of uppercase and
    // lowercase letters"), and the published length bound.
    let refused: Vec<(&str, String)> = vec![
        ("opens with a digit", "9lives".to_string()),
        ("opens with a slash", "/leading".to_string()),
        ("ends with a slash", "trailing/".to_string()),
        ("carries two slashes in a row", "double//slash".to_string()),
        ("carries a space", "two words".to_string()),
        ("carries punctuation", "bang!".to_string()),
        ("is the reserved prefix in lowercase", "aws/managed".to_string()),
        ("is the reserved prefix in uppercase", "AWS/MANAGED".to_string()),
        ("is the reserved prefix in mixed case", "Aws/Managed".to_string()),
        (
            "is one character past the length bound",
            format!("A{}", "b".repeat(MAX_ALIAS_NAME_LENGTH)),
        ),
    ];

    for (label, alias) in &refused {
        let created = client
            .send(
                "POST",
                "/profiles",
                Some(json!({
                    "name": "refused-alias",
                    "roleArns": [format!("arn:aws:iam::{ACCOUNT}:role/RefusedAlias")],
                    "aliasName": alias,
                })),
            )
            .await;
        assert_eq!(
            (created.status, created.error_code.as_str()),
            (400, "ValidationException"),
            "case {label:?}: an alias name outside the published form must be refused, got \
             {created:?}"
        );
        assert!(
            created
                .message()
                .is_some_and(|message| message.contains("aliasName")),
            "case {label:?}: the refusal must name the member it refused, got {:?}",
            created.message()
        );
    }

    // Nothing was created by any of those refusals: the account holds no profile at all.
    let listed = client.send("GET", "/profiles", None).await;
    assert_eq!(
        listed.body.pointer("/profiles"),
        Some(&json!([])),
        "a refused create must store nothing, got {listed:?}"
    );

    // And the same rule holds on the update path, which leaves the alias a resource already
    // carries exactly where it was.
    let created = client
        .send(
            "POST",
            "/profiles",
            Some(json!({
                "name": "keeps-its-alias",
                "roleArns": [format!("arn:aws:iam::{ACCOUNT}:role/KeepsItsAlias")],
                "aliasName": "kept",
            })),
        )
        .await;
    let id = member(&created.detail("the update path", "profile"), "profileId")
        .expect("a created profile reports its id");
    for (label, alias) in &refused {
        let updated = client
            .send(
                "PATCH",
                &format!("/profile/{id}"),
                Some(json!({"aliasName": alias})),
            )
            .await;
        assert_eq!(
            (updated.status, updated.error_code.as_str()),
            (400, "ValidationException"),
            "case {label:?}: an update to an alias outside the published form must be refused, \
             got {updated:?}"
        );
        let read = client.send("GET", &format!("/profile/{id}"), None).await;
        assert_eq!(
            member(&read.detail("the update path", "profile"), "aliasName").as_deref(),
            Some("kept"),
            "case {label:?}: a refused update must leave the held alias in place, got {read:?}"
        );
    }
}

/// Rule 5: a profile's trusted-identity-propagation settings are stored as submitted,
/// replaced WHOLE by an update that carries them, and left alone by one that does not.
#[tokio::test]
async fn trusted_identity_propagation_settings_are_stored_and_replaced_whole() {
    let client = Client::new();
    // The rows differ along how much of the configuration the request fills in: every field,
    // and the required field alone. Both values of `TipSubjectType` and both of
    // `TipSubjectSource` appear (`smithy_query(query="shape",
    // shape="TipSubjectType,TipSubjectSource")`).
    let configurations = [
        (
            "every field",
            json!({
                "status": "ENABLED",
                "subjectType": "workload",
                "subjectSource": "x509Subject/CN",
            }),
        ),
        (
            "the status alone",
            json!({"status": "DISABLED"}),
        ),
        (
            "a user subject read from the SAN",
            json!({
                "status": "ENABLED",
                "subjectType": "user",
                "subjectSource": "x509SAN/URI",
            }),
        ),
    ];

    for (label, configuration) in &configurations {
        let created = client
            .send(
                "POST",
                "/profiles",
                Some(json!({
                    "name": "tip-profile",
                    "roleArns": [format!("arn:aws:iam::{ACCOUNT}:role/Tip{}", label.len())],
                    "tipConfiguration": configuration,
                })),
            )
            .await;
        assert_eq!(
            created.status, 201,
            "case {label:?}: a create carrying TIP settings must be served, got {created:?}"
        );
        let detail = created.detail(label, "profile");
        assert_eq!(
            detail.get("tipConfiguration"),
            Some(configuration),
            "case {label:?}: the profile must hold the settings as submitted, got {detail:?}"
        );
        let id = member(&detail, "profileId").expect("a created profile reports its id");

        // An update that carries no `tipConfiguration` leaves the settings where they are.
        let renamed = client
            .send(
                "PATCH",
                &format!("/profile/{id}"),
                Some(json!({"name": "tip-renamed"})),
            )
            .await;
        assert_eq!(
            renamed.detail(label, "profile").get("tipConfiguration"),
            Some(configuration),
            "case {label:?}: an update that omits the settings must leave them, got {renamed:?}"
        );

        // One that carries them REPLACES them whole: a field it omits is not kept from the
        // settings it replaced.
        let replacement = json!({"status": "ENABLED"});
        let replaced = client
            .send(
                "PATCH",
                &format!("/profile/{id}"),
                Some(json!({"tipConfiguration": replacement})),
            )
            .await;
        assert_eq!(
            replaced.detail(label, "profile").get("tipConfiguration"),
            Some(&replacement),
            "case {label:?}: an update carrying settings must replace them whole, got \
             {replaced:?}"
        );
        let read = client.send("GET", &format!("/profile/{id}"), None).await;
        assert_eq!(
            read.detail(label, "profile").get("tipConfiguration"),
            Some(&replacement),
            "case {label:?}: the replacement must be what the profile holds, got {read:?}"
        );
    }

    // A profile created without the member holds no settings at all, so no read reports any.
    let plain = client
        .send(
            "POST",
            "/profiles",
            Some(json!({
                "name": "no-tip-profile",
                "roleArns": [format!("arn:aws:iam::{ACCOUNT}:role/NoTip")],
            })),
        )
        .await;
    assert_eq!(
        plain.detail("no settings", "profile").get("tipConfiguration"),
        None,
        "a profile created without TIP settings must report none, got {plain:?}"
    );
}

/// Rule 6: whether a trust anchor checks CRL distribution points is the request's own
/// choice, on the create and on the update alike.
#[tokio::test]
async fn crl_distribution_point_revocation_is_the_requests_own_choice() {
    let client = Client::new();
    // The rows differ along what the create said about the flag: nothing, off, and on.
    let creates: [(&str, Option<bool>, bool); 3] = [
        ("omitted", None, false),
        ("set off", Some(false), false),
        ("set on", Some(true), true),
    ];

    for (label, submitted, expected) in creates {
        let mut body = json!({
            "name": "crl-dp-anchor",
            "source": {
                "sourceType": "CERTIFICATE_BUNDLE",
                "sourceData": {"x509CertificateData": CERTIFICATE_BUNDLE_PEM},
            },
        });
        if let Some(flag) = submitted {
            body["crlDpRevocationEnabled"] = json!(flag);
        }
        let created = client.send("POST", "/trustanchors", Some(body)).await;
        assert_eq!(
            created.status, 201,
            "case {label:?}: the create must be served, got {created:?}"
        );
        let detail = created.detail(label, "trustAnchor");
        assert_eq!(
            detail.get("crlDpRevocationEnabled"),
            Some(&json!(expected)),
            "case {label:?}: expected crlDpRevocationEnabled {expected}, got {detail:?}"
        );
        let id = member(&detail, "trustAnchorId").expect("a created anchor reports its id");

        // And an update moves it, in either direction, while an update that omits it leaves
        // the flag where it was.
        for flipped in [!expected, expected] {
            let updated = client
                .send(
                    "PATCH",
                    &format!("/trustanchor/{id}"),
                    Some(json!({"crlDpRevocationEnabled": flipped})),
                )
                .await;
            assert_eq!(
                updated
                    .detail(label, "trustAnchor")
                    .get("crlDpRevocationEnabled"),
                Some(&json!(flipped)),
                "case {label:?}: an update must write crlDpRevocationEnabled {flipped}, got \
                 {updated:?}"
            );
        }
        let renamed = client
            .send(
                "PATCH",
                &format!("/trustanchor/{id}"),
                Some(json!({"name": "crl-dp-renamed"})),
            )
            .await;
        assert_eq!(
            renamed
                .detail(label, "trustAnchor")
                .get("crlDpRevocationEnabled"),
            Some(&json!(expected)),
            "case {label:?}: an update that omits the flag must leave it, got {renamed:?}"
        );
    }
}
