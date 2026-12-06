// SPDX-License-Identifier: CC0-1.0

//! WHETHER the `KmsKeyIdentifier` a resource of this service is configured with resolves to a
//! key at all, end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.<Operation>`) through the real `MultiServiceRouter` with KMS and
//! Secrets Manager mounted beside EventBridge on one engine — so the alias is resolved where
//! its own handlers wrote it and the outcome is asserted where a client sees it: in the
//! refusal, and in what the resource reports back afterwards.
//!
//! The RULE asserted here. "The identifier can be the key Amazon Resource Name (ARN), KeyId,
//! key alias, or key alias ARN"
//! (`smithy_query(query="doc",shape="CreateEventBusRequest",member="KmsKeyIdentifier")`), so
//! an identifier in either ALIAS spelling names no key by itself: it names a pointer this
//! account and Region either hold one of or do not, and EventBridge resolves it through KMS
//! before it writes anything. An alias nothing holds resolves to no key, so the call is
//! refused with HTTP 400 `ValidationException` naming the KMS resource the identifier names,
//! and no resource state changes: a refused create leaves no resource and a refused update
//! leaves the resource on the key it had. An alias that IS held resolves to the key it points
//! at and the identical configuration is accepted, in both spellings.
//!
//! And: "if you do not specify a customer managed key identifier, EventBridge uses an Amazon
//! Web Services owned key to encrypt events on the event bus" (the same member), so the EMPTY
//! identifier specifies none — it is how a caller moves a resource OFF its customer managed
//! key, which is what re-enables schema discovery on a bus ("to enable schema discovery on an
//! event bus, choose to use an Amazon Web Services owned key", the same member) — and the
//! resource stops reporting a key rather than keeping the one it had.
//!
//! The tables span the class rather than one recorded case: the rows differ along the SPELLING
//! of the alias (a bare `alias/<name>` and an alias ARN), along the FORM of the name (a plain
//! name, one with a path segment, one at the published length bound of an alias name), along
//! the RESOURCE whose key it is (an event bus, an archive, a connection) and along which
//! writer of a `KmsKeyIdentifier` is called — the two writers of each of those three
//! resources, which is everywhere the rule holds. One row holds the request fixed and moves
//! KMS instead, by deleting the alias between two identical calls.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::SERVICE_PRINCIPAL;
use service_com_amazonaws_eventbridge_awsevents::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for. Deliberately NOT the store's fallback
/// Region, so an ARN that ignored the request's credential scope would show up as a wrong
/// Region segment rather than passing by accident.
const REGION: &str = "eu-west-2";

/// The actions the EventBridge user guide's key policy for an encrypted resource lists, which
/// is the statement an account writes such a key with. Every key below carries it, so no row
/// here is decided by the key's POLICY.
const RESOURCE_KEY_ACTIONS: [&str; 4] = [
    "kms:DescribeKey",
    "kms:GenerateDataKey",
    "kms:Decrypt",
    "kms:ReEncrypt*",
];

/// `AliasNameType`'s modelled `@length(min: 1, max: 256)`, the `alias/` prefix included, from
/// `smithy_query(query="shape",shape="AliasNameType")` on
/// `services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json`.
const MAX_ALIAS_NAME_LEN: usize = 256;

/// The bus whose events every archive below keeps.
const ARCHIVED_BUS: &str = "archived-bus";

/// This emulator's account id — the account segment of every ARN it mints.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// The emulator: EventBridge, KMS and Secrets Manager on ONE engine. KMS because the alias a
/// `KmsKeyIdentifier` names is that service's resource, and Secrets Manager because a
/// connection's credential is held in a secret that service holds.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_kms_trentservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(engine),
    );
    router
}

/// One `awsJson` RPC call against the service whose signing name is `signing_name` — the
/// credential scope is what routes it.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTEST/20260101/{REGION}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&payload).unwrap_or_else(|error| {
            panic!(
                "{operation} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&payload)
            )
        })
    };
    (status, parsed)
}

/// One EventBridge call.
async fn events(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(router, "events", "AWSEvents", operation, body).await
}

/// One KMS call that must answer 200.
async fn kms(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = rpc(router, "kms", "TrentService", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: KMS {operation} answered {status}: {answered}"
    );
    answered
}

/// An ARN of a KMS resource of this account and Region, built here rather than read from the
/// implementation.
fn kms_arn(resource: &str) -> String {
    format!("arn:aws:kms:{REGION}:{}:{resource}", account())
}

/// The KMS resource an identifier names, in the one spelling that says which account and
/// Region it is in: the spelling a resource reports its key back under, and the one a refusal
/// names. Written here independently of the implementation.
fn named_resource(identifier: &str) -> String {
    if identifier.starts_with("arn:") {
        return identifier.to_string();
    }
    let resource = if identifier.starts_with("alias/") {
        identifier.to_string()
    } else {
        format!("key/{identifier}")
    };
    kms_arn(&resource)
}

/// The statement every key policy below carries beside the one admitting this service: the
/// account root's own authority over its key, which is what `CreateKey` writes.
fn root_statement() -> Value {
    json!({
        "Sid": "Enable IAM policies",
        "Effect": "Allow",
        "Principal": { "AWS": format!("arn:aws:iam::{}:root", account()) },
        "Action": "kms:*",
        "Resource": "*",
    })
}

/// The key policy every key below carries: the root's own authority, and this service's use of
/// the key for the actions an encrypted resource needs.
fn key_policy() -> String {
    json!({
        "Version": "2012-10-17",
        "Id": "key-default",
        "Statement": [
            root_statement(),
            {
                "Effect": "Allow",
                "Principal": { "Service": SERVICE_PRINCIPAL },
                "Action": RESOURCE_KEY_ACTIONS,
                "Resource": "*",
            },
        ],
    })
    .to_string()
}

/// A symmetric encryption key this account holds, whose policy admits this service, answered
/// as its key ARN.
async fn given_key(router: &MultiServiceRouter, case: &str) -> String {
    let created = kms(
        router,
        case,
        "CreateKey",
        &json!({ "KeySpec": "SYMMETRIC_DEFAULT", "Policy": key_policy() }),
    )
    .await;
    created["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no KeyMetadata.Arn in {created}"))
        .to_string()
}

/// An alias of `key_arn`, held by this account and Region under `alias_name`.
async fn given_alias(router: &MultiServiceRouter, case: &str, alias_name: &str, key_arn: &str) {
    kms(
        router,
        case,
        "CreateAlias",
        &json!({ "AliasName": alias_name, "TargetKeyId": key_arn }),
    )
    .await;
}

/// The reason clause a refusal of an identifier KMS resolves nothing for carries, beside the
/// sibling refusal of the same member ("Specified KMS Key is not symmetric." for a key of the
/// wrong kind, asserted by `tests/all/customer_managed_key_must_be_symmetric.rs`): the same
/// subject, with the fault that fails this rule. Written out here rather than imported, so a
/// refusal stating something else cannot pass.
const KEY_DOES_NOT_EXIST: &str = "Specified KMS Key does not exist.";

/// The whole sentence a configuration whose alias resolves to nothing is refused with: the KMS
/// resource the identifier names, and the fault of that resource.
fn unresolved_message(identifier: &str) -> String {
    format!(
        "Parameter {} is not valid. Reason: {KEY_DOES_NOT_EXIST}",
        named_resource(identifier)
    )
}

/// The three resources of this service that carry a customer managed key, which is everywhere
/// the rule holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resource {
    Bus,
    Archive,
    Connection,
}

/// The two writers of one resource's `KmsKeyIdentifier`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Writer {
    Create,
    Update,
}

impl Resource {
    /// Every resource kind, so no table here names only one.
    fn all() -> [Self; 3] {
        [Self::Bus, Self::Archive, Self::Connection]
    }

    fn operation(self, writer: Writer) -> &'static str {
        match (self, writer) {
            (Self::Bus, Writer::Create) => "CreateEventBus",
            (Self::Bus, Writer::Update) => "UpdateEventBus",
            (Self::Archive, Writer::Create) => "CreateArchive",
            (Self::Archive, Writer::Update) => "UpdateArchive",
            (Self::Connection, Writer::Create) => "CreateConnection",
            (Self::Connection, Writer::Update) => "UpdateConnection",
        }
    }

    /// The request `writer` configures the resource `name` with `key` — omitting the member
    /// entirely when the row names no key.
    fn request(self, writer: Writer, name: &str, key: Option<&str>) -> Value {
        let mut body = match (self, writer) {
            (Self::Bus, _) => json!({ "Name": name }),
            (Self::Archive, Writer::Create) => json!({
                "ArchiveName": name,
                "EventSourceArn": format!(
                    "arn:aws:events:{REGION}:{}:event-bus/{ARCHIVED_BUS}",
                    account()
                ),
            }),
            (Self::Archive, Writer::Update) => json!({ "ArchiveName": name }),
            (Self::Connection, Writer::Create) => json!({
                "Name": name,
                "AuthorizationType": "API_KEY",
                "AuthParameters": {
                    "ApiKeyAuthParameters": {
                        "ApiKeyName": "x-api-key",
                        "ApiKeyValue": "sekrit-api-key-value",
                    },
                },
            }),
            (Self::Connection, Writer::Update) => json!({ "Name": name }),
        };
        if let Some(key) = key {
            body["KmsKeyIdentifier"] = json!(key);
        }
        body
    }

    /// The read every verdict here is asserted through, which is where a client looks for the
    /// resource's key.
    fn reader(self) -> &'static str {
        match self {
            Self::Bus => "DescribeEventBus",
            Self::Archive => "DescribeArchive",
            Self::Connection => "DescribeConnection",
        }
    }

    fn read_request(self, name: &str) -> Value {
        match self {
            Self::Archive => json!({ "ArchiveName": name }),
            Self::Bus | Self::Connection => json!({ "Name": name }),
        }
    }

    /// Whether the WRITER's own answer carries the resource's `KmsKeyIdentifier`: only the
    /// event-bus writers declare that member in their output
    /// (`smithy_query(query="operation",operation="CreateEventBus,UpdateEventBus,CreateArchive,UpdateArchive,CreateConnection,UpdateConnection")`
    /// — an archive's and a connection's answers carry the resource's ARN and state alone),
    /// so for the other two the key is asserted through the read alone.
    fn answers_with_the_key(self) -> bool {
        self == Self::Bus
    }

    /// The refusal clause this resource's calls open with: a connection's refusals name the
    /// call that failed first (`Failed to <verb> the connection(s).`), which a bus's and an
    /// archive's do not.
    fn refusal(self, writer: Writer, identifier: &str) -> String {
        let reason = unresolved_message(identifier);
        match self {
            Self::Connection => {
                let verb = match writer {
                    Writer::Create => "create",
                    Writer::Update => "update",
                };
                format!("Failed to {verb} the connection(s). {reason}")
            }
            Self::Bus | Self::Archive => reason,
        }
    }
}

/// What the resource `name` reports its customer managed key as: `Some(identifier)` for one on
/// a customer managed key, `None` for one on the Amazon Web Services owned key — and `None`
/// for a resource a refused create never brought into being, whose absence is asserted as the
/// missing-resource refusal a read answers.
async fn reported_key(
    router: &MultiServiceRouter,
    case: &str,
    resource: Resource,
    name: &str,
) -> Option<String> {
    let (status, body) = events(
        router,
        resource.reader(),
        &resource.read_request(name),
    )
    .await;
    if status != 200 {
        assert_eq!(
            body["__type"],
            json!("ResourceNotFoundException"),
            "case {case:?}: expected {} to report the resource missing, got {status}: {body}",
            resource.reader()
        );
        return None;
    }
    body["KmsKeyIdentifier"].as_str().map(str::to_string)
}

/// Whether the resource `name` exists at all, read through the same reader.
async fn exists(
    router: &MultiServiceRouter,
    resource: Resource,
    name: &str,
) -> bool {
    let (status, _) = events(
        router,
        resource.reader(),
        &resource.read_request(name),
    )
    .await;
    status == 200
}

/// The resource `name`, created on `key` — which must be accepted, since every row's setup
/// stands on a key this account holds.
async fn given_resource(
    router: &MultiServiceRouter,
    case: &str,
    resource: Resource,
    name: &str,
    key: Option<&str>,
) {
    let (status, created) = events(
        router,
        resource.operation(Writer::Create),
        &resource.request(Writer::Create, name, key),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: {} answered {status}: {created}",
        resource.operation(Writer::Create)
    );
}

/// The bus every archive below keeps the events of.
async fn given_archived_bus(router: &MultiServiceRouter, case: &str) {
    let (status, created) =
        events(router, "CreateEventBus", &json!({ "Name": ARCHIVED_BUS })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateEventBus {ARCHIVED_BUS} answered {status}: {created}"
    );
}

/// The identifiers that name an alias this account and Region hold none of, each with the
/// reason it is in the table.
///
/// The rows differ along the SPELLING the alias is named by and the FORM of its name — a
/// plain name, one carrying a path segment, and one at the published length bound of an alias
/// name ([`MAX_ALIAS_NAME_LEN`]).
fn unresolvable_aliases() -> Vec<(&'static str, String)> {
    let longest = format!("alias/{}", "a".repeat(MAX_ALIAS_NAME_LEN - "alias/".len()));
    vec![
        ("a bare alias name no alias holds", "alias/absent-key".to_string()),
        (
            "the same alias named by its alias ARN",
            kms_arn("alias/absent-key"),
        ),
        (
            "an alias name carrying a path segment",
            "alias/team/absent-key".to_string(),
        ),
        (
            "an alias name at the published length bound",
            longest.clone(),
        ),
        (
            "that longest alias name as an alias ARN",
            kms_arn(&longest),
        ),
    ]
}

/// RULE: an identifier naming an alias this account and Region hold none of resolves to no
/// key, so every writer of a `KmsKeyIdentifier` refuses it with HTTP 400 `ValidationException`
/// naming the KMS resource it names — and nothing is written: a refused create leaves no
/// resource, and a refused update leaves the resource on the key it had.
#[tokio::test]
async fn an_alias_no_alias_holds_is_refused_by_every_writer_of_a_key_identifier() {
    let router = emulator();
    let setup = "the key every resource of this suite starts on";
    let key_arn = given_key(&router, setup).await;
    given_archived_bus(&router, setup).await;

    // The ground the rule rests on, asserted where a client reads it: KMS itself answers
    // that it holds no alias of this name, which is the only answer EventBridge refuses a
    // configuration on.
    for (case, identifier) in unresolvable_aliases() {
        let (status, answered) =
            rpc(&router, "kms", "TrentService", "DescribeKey", &json!({ "KeyId": identifier })).await;
        assert_eq!(
            status, 400,
            "case {case:?}: KMS DescribeKey must refuse the absent alias, got {status}: \
             {answered}"
        );
        assert_eq!(
            answered["__type"], json!("NotFoundException"),
            "case {case:?}: expected NotFoundException from KMS, got {answered}"
        );
    }

    for (index, (row, identifier)) in unresolvable_aliases().iter().enumerate() {
        for resource in Resource::all() {
            for writer in [Writer::Create, Writer::Update] {
                let operation = resource.operation(writer);
                let case = format!("{operation} with {row}");
                let case = case.as_str();
                let name = format!("keyed-{index}-{}", operation.to_lowercase());

                // The update leg's resource exists already, on a key this account holds,
                // so a refused update has a key to read back.
                if writer == Writer::Update {
                    given_resource(&router, case, resource, &name, Some(&key_arn)).await;
                }

                let (status, answered) = events(
                    &router,
                    operation,
                    &resource.request(writer, &name, Some(identifier)),
                )
                .await;
                assert_eq!(
                    status, 400,
                    "case {case:?}: the configuration must be refused, got {status}: {answered}"
                );
                assert_eq!(
                    answered["__type"],
                    json!("ValidationException"),
                    "case {case:?}: expected ValidationException, got {answered}"
                );
                let expected = resource.refusal(writer, identifier);
                assert_eq!(
                    answered["message"],
                    json!(expected),
                    "case {case:?}: expected the message {expected:?}, got {answered}"
                );

                let reported = reported_key(&router, case, resource, &name).await;
                match writer {
                    Writer::Create => assert!(
                        !exists(&router, resource, &name).await,
                        "case {case:?}: the refused create must have created no resource, \
                         which reports {reported:?}"
                    ),
                    Writer::Update => assert_eq!(
                        reported.as_deref(),
                        Some(key_arn.as_str()),
                        "case {case:?}: the refused update must leave the resource on \
                         {key_arn:?}, got {reported:?}"
                    ),
                }
            }
        }
    }
}

/// RULE: an alias this account and Region DO hold resolves to the key it points at, so the
/// identical configuration is accepted in both spellings and the resource reports the alias it
/// was configured with, as the ARN of that alias.
#[tokio::test]
async fn an_alias_that_is_held_is_accepted_in_both_spellings_by_every_writer() {
    let router = emulator();
    let setup = "an alias of a symmetric encryption key";
    let key_arn = given_key(&router, setup).await;
    let alias = "alias/resource-key";
    given_alias(&router, setup, alias, &key_arn).await;
    given_archived_bus(&router, setup).await;

    let spellings = [
        ("the key alias", alias.to_string()),
        ("the key alias ARN", kms_arn(alias)),
    ];
    for (index, (spelling, identifier)) in spellings.iter().enumerate() {
        for resource in Resource::all() {
            for writer in [Writer::Create, Writer::Update] {
                let operation = resource.operation(writer);
                let case = format!("{operation} named by {spelling}");
                let case = case.as_str();
                let name = format!("held-{index}-{}", operation.to_lowercase());

                // The update leg starts on the KEY ARN, so what the update writes is
                // visible as a change rather than as what was already there.
                if writer == Writer::Update {
                    given_resource(&router, case, resource, &name, Some(&key_arn)).await;
                }

                let (status, answered) = events(
                    &router,
                    operation,
                    &resource.request(writer, &name, Some(identifier)),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: the configuration must be accepted, got {status}: \
                     {answered}"
                );
                let expected = named_resource(identifier);
                if resource.answers_with_the_key() {
                    assert_eq!(
                        answered["KmsKeyIdentifier"],
                        json!(expected),
                        "case {case:?}: the answer must report {expected:?}, got {answered}"
                    );
                }
                let reported = reported_key(&router, case, resource, &name).await;
                assert_eq!(
                    reported.as_deref(),
                    Some(expected.as_str()),
                    "case {case:?}: expected the resource on {expected:?}, got {reported:?}"
                );
            }
        }
    }
}

/// RULE: the verdict is a fact of what KMS holds, not of the request — removing the alias
/// between two IDENTICAL calls turns the accepted one into the refused one, with nothing about
/// the request or the resource changed in between.
#[tokio::test]
async fn deleting_the_alias_turns_the_identical_configuration_into_a_refusal() {
    let case = "an alias deleted between two identical calls";
    let router = emulator();
    let key_arn = given_key(&router, case).await;
    let alias = "alias/re-pointed";
    given_alias(&router, case, alias, &key_arn).await;
    given_archived_bus(&router, case).await;

    for resource in Resource::all() {
        let name = format!("flipped-{}", resource.operation(Writer::Create).to_lowercase());
        given_resource(&router, case, resource, &name, Some(alias)).await;
        let expected = named_resource(alias);
        let reported = reported_key(&router, case, resource, &name).await;
        assert_eq!(
            reported.as_deref(),
            Some(expected.as_str()),
            "case {case:?}: expected the resource on {expected:?} while the alias is held, \
             got {reported:?}"
        );

        // The alias is removed; the resource's own configuration is untouched.
        kms(
            &router,
            case,
            "DeleteAlias",
            &json!({ "AliasName": alias }),
        )
        .await;

        let (status, answered) = events(
            &router,
            resource.operation(Writer::Update),
            &resource.request(Writer::Update, &name, Some(alias)),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: the same configuration must be refused once the alias is gone, \
             got {status}: {answered}"
        );
        let expected_message = resource.refusal(Writer::Update, alias);
        assert_eq!(
            answered["message"],
            json!(expected_message),
            "case {case:?}: expected the message {expected_message:?}, got {answered}"
        );

        // Held again, the identical call goes through: the alias is what moved.
        given_alias(&router, case, alias, &key_arn).await;
        let (status, answered) = events(
            &router,
            resource.operation(Writer::Update),
            &resource.request(Writer::Update, &name, Some(alias)),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the identical call must be accepted once the alias is held \
             again, got {status}: {answered}"
        );
        let reported = reported_key(&router, case, resource, &name).await;
        assert_eq!(
            reported.as_deref(),
            Some(expected.as_str()),
            "case {case:?}: expected the resource on {expected:?} again, got {reported:?}"
        );
    }
}

/// RULE: the EMPTY identifier specifies no customer managed key, so a create stores none and
/// an update moves the resource back to the Amazon Web Services owned key — the resource stops
/// reporting a `KmsKeyIdentifier` rather than reporting an identifier spelled with no
/// characters, and a later update of another member leaves it cleared.
#[tokio::test]
async fn an_empty_key_identifier_moves_a_resource_to_the_aws_owned_key() {
    let router = emulator();
    let setup = "the key a resource starts on before it is cleared";
    let key_arn = given_key(&router, setup).await;
    let alias = "alias/cleared-key";
    given_alias(&router, setup, alias, &key_arn).await;
    given_archived_bus(&router, setup).await;

    // The rows differ along the spelling the resource was keyed by, so clearing is not
    // keyed to how the key was named.
    let keyed_by = [
        ("the key ARN", key_arn.clone()),
        ("the key alias", alias.to_string()),
    ];
    for (index, (spelling, identifier)) in keyed_by.iter().enumerate() {
        for resource in Resource::all() {
            let case = format!(
                "{} keyed by {spelling}, then cleared",
                resource.operation(Writer::Update)
            );
            let case = case.as_str();
            let name = format!(
                "cleared-{index}-{}",
                resource.operation(Writer::Create).to_lowercase()
            );
            given_resource(&router, case, resource, &name, Some(identifier)).await;
            let expected = named_resource(identifier);
            let reported = reported_key(&router, case, resource, &name).await;
            assert_eq!(
                reported.as_deref(),
                Some(expected.as_str()),
                "case {case:?}: expected the resource on {expected:?} before the clear, got \
                 {reported:?}"
            );

            let (status, answered) = events(
                &router,
                resource.operation(Writer::Update),
                &resource.request(Writer::Update, &name, Some("")),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: clearing the key must be accepted, got {status}: {answered}"
            );
            assert!(
                answered.get("KmsKeyIdentifier").is_none_or(Value::is_null),
                "case {case:?}: an answer that reports the key must report none of it, got \
                 {answered}"
            );
            let reported = reported_key(&router, case, resource, &name).await;
            assert_eq!(
                reported, None,
                "case {case:?}: expected the resource on the Amazon Web Services owned key, \
                 got {reported:?}"
            );

            // A later update that names another member leaves the cleared key cleared.
            let mut another = resource.request(Writer::Update, &name, None);
            another["Description"] = json!("after the clear");
            let (status, answered) = events(
                &router,
                resource.operation(Writer::Update),
                &another,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the later update must be accepted, got {status}: {answered}"
            );
            let reported = reported_key(&router, case, resource, &name).await;
            assert_eq!(
                reported, None,
                "case {case:?}: the resource must still report no key, got {reported:?}"
            );
        }
    }

    // A CREATE that names the empty identifier stores no key either, so the two writers of
    // each resource read the member the same way.
    for resource in Resource::all() {
        let case = format!("{} naming the empty identifier", resource.operation(Writer::Create));
        let case = case.as_str();
        let name = format!(
            "born-clear-{}",
            resource.operation(Writer::Create).to_lowercase()
        );
        given_resource(&router, case, resource, &name, Some("")).await;
        let reported = reported_key(&router, case, resource, &name).await;
        assert_eq!(
            reported, None,
            "case {case:?}: expected the resource on the Amazon Web Services owned key, got \
             {reported:?}"
        );
    }
}
