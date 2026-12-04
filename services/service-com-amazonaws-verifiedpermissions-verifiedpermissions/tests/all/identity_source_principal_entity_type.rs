// SPDX-License-Identifier: CC0-1.0

//! Who may hold the service's own default `principalEntityType`.
//!
//! The rule under test, one sentence: an identity source's stored
//! `principalEntityType` is only ever a value the CALLER named or the default of
//! the provider kind the source actually points at, so a write — by either
//! writer of that member — that would leave the service's Cognito-only default on
//! a provider kind with no default of its own is refused with a 400
//! `ValidationException` naming `principalEntityType`, and persists nothing.
//!
//! `CreateIdentitySource` states half of it already: it resolves an omitted
//! member to [`DEFAULT_COGNITO_PRINCIPAL_ENTITY_TYPE`] for a Cognito user pool
//! source and refuses an OIDC source that names none, because an OIDC source's
//! principals are of a type only the caller's Cedar schema supplies.
//! `UpdateIdentitySource` writes the same member, so the rule is the same there:
//! a value the caller once named carries over, a value the SERVICE defaulted does
//! not follow the source onto another provider kind.
//!
//! Every row drives a source through a SEQUENCE of updates, because the member's
//! provenance — caller-named or service-defaulted — is what each write decides,
//! and only a sequence can tell the two apart. Every assertion goes over the wire
//! through the shared [`crate::harness`], so a refusal only counts when nothing
//! reached state behind it.
//!
//! The second rule here is about READING the same stored member back: the member
//! admits any string (`^.*$`), so a store can hold an entity type Cedar will not
//! read, and the principal entity a token-based authorization call builds out of
//! it is the SERVICE's own contribution to the entity store it evaluates. Such a
//! value therefore leaves the call unanswerable for reasons no member of the
//! request carries, which is the modelled `InternalServerException` and not a
//! `ValidationException` naming the caller's `entities` — while an entity type the
//! CALLER supplied in that member stays its own 400, naming the member it arrived
//! in. The sibling member `groupEntityType` needs none of this: its modelled
//! `pattern` IS the entity-type grammar, so every writer refuses a value Cedar
//! cannot read at the boundary.

use serde_json::{json, Value};
use service_com_amazonaws_verifiedpermissions_verifiedpermissions::state::DEFAULT_COGNITO_PRINCIPAL_ENTITY_TYPE;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, error_code, fault_message, field_list, ok, router, store_with_validation_off,
    user_pool_arn,
};
// The suite that owns this test crate's policy writer, and the one that owns the compact
// JWS an external OIDC provider mints and the `exp` claim that keeps it live.
use crate::is_authorized_with_token::policy;
use crate::oidc_identity_source_authorization::{live, token};

/// The region every request in this suite is signed for, so a pool ARN and the
/// emulator agree on the region.
const REGION: &str = crate::harness::SIGNING_REGION;

/// An OIDC issuer: a provider OUTSIDE the emulator, accepted as given (the
/// model's `^https://.*$`).
const OIDC_ISSUER: &str = "https://auth.example.com";

/// A second issuer, for a row that replaces one OIDC provider with another.
const OTHER_OIDC_ISSUER: &str = "https://accounts.example.org/tenant";

/// The member a refusal of this rule addresses: `principalEntityType`, which both
/// writers declare at the top level of their input
/// (`smithy_query(query="operation", operation="CreateIdentitySource,UpdateIdentitySource")`).
const PRINCIPAL_ENTITY_TYPE_POINTER: &str = "/principalEntityType";

/// What one write of an identity source answers, and what every read of it must
/// report afterwards.
#[derive(Debug, Clone, Copy)]
enum Expect {
    /// Accepted, leaving this `principalEntityType` stored.
    Stores(&'static str),
    /// Refused with the 400 `ValidationException` naming `principalEntityType`,
    /// leaving the source exactly as it was.
    Refused,
}

/// One update in a row's sequence: the request members beside the ids, and what
/// the write must answer.
#[derive(Debug, Clone)]
struct Step {
    update: Value,
    expect: Expect,
}

/// One row: the identity source a create puts in the store, and the updates it is
/// then driven through, in order.
#[derive(Debug, Clone)]
struct Row {
    case: &'static str,
    create: Value,
    steps: Vec<Step>,
}

/// An OIDC provider description, as either writer's configuration union carries
/// it.
fn oidc(issuer: &str) -> Value {
    json!({ "openIdConnectConfiguration": {
        "issuer": issuer,
        "tokenSelection": { "accessTokenOnly": { "principalIdClaim": "sub" } },
    } })
}

/// A Cognito user pool provider description, naming a pool the user-pool service
/// really holds.
fn cognito(arn: &str) -> Value {
    json!({ "cognitoUserPoolConfiguration": { "userPoolArn": arn } })
}

/// The `principalEntityType` `ListIdentitySources` reports for one source of
/// `store_id` — the other read of the same stored member, so a row proves both
/// reads agree.
async fn listed_principal_entity_type(
    router: &MultiServiceRouter,
    store_id: &str,
    source_id: &str,
) -> Value {
    let listed = ok(
        router,
        "ListIdentitySources",
        &json!({ "policyStoreId": store_id }),
    )
    .await;
    listed["identitySources"]
        .as_array()
        .and_then(|sources| {
            sources
                .iter()
                .find(|source| source["identitySourceId"] == json!(source_id))
        })
        .map(|source| source["principalEntityType"].clone())
        .unwrap_or(Value::Null)
}

/// The union arm a configuration carries, as the member name the request spelled
/// it with — what a read must report back for a replacement to have landed.
fn arm(configuration: &Value) -> String {
    configuration
        .as_object()
        .and_then(|members| members.keys().next().cloned())
        .unwrap_or_default()
}

/// RULE: the stored `principalEntityType` is the caller's value where the caller
/// named one and the default of the provider kind the source points at otherwise,
/// so an update that would leave the Cognito-only default on an OpenID Connect
/// source is refused and changes nothing.
///
/// The rows span the provider kind the source starts on (Cognito, OIDC) and the
/// one it is updated to (the same kind, the other kind), whether the member was
/// named on the create, on a later update or never, the case where the caller
/// names the service's own default value ITSELF — which is a choice, not a default
/// — and the length of the sequence, so a defaulted value is followed across
/// several writes.
#[tokio::test]
async fn a_defaulted_principal_entity_type_never_crosses_to_another_provider_kind() {
    let router = router();
    let pool = crate::harness::user_pool(&router, "entity-type-pool").await;
    let arn = user_pool_arn(REGION, &pool);
    let other_pool = crate::harness::user_pool(&router, "entity-type-other-pool").await;
    let other_arn = user_pool_arn(REGION, &other_pool);

    let rows: Vec<Row> = vec![
        Row {
            // The default follows the source while it stays on the kind the
            // default belongs to.
            case: "the Cognito default, updated to another Cognito pool",
            create: json!({ "configuration": cognito(&arn) }),
            steps: vec![Step {
                update: json!({ "updateConfiguration": cognito(&other_arn) }),
                expect: Expect::Stores(DEFAULT_COGNITO_PRINCIPAL_ENTITY_TYPE),
            }],
        },
        Row {
            // The defect this suite was written for: the update crosses to OIDC
            // carrying nothing, so there is no entity type left to report.
            case: "the Cognito default, updated to OIDC naming no entity type",
            create: json!({ "configuration": cognito(&arn) }),
            steps: vec![
                Step {
                    update: json!({ "updateConfiguration": oidc(OIDC_ISSUER) }),
                    expect: Expect::Refused,
                },
                // The same update, with the member the refusal asked for.
                Step {
                    update: json!({
                        "principalEntityType": "MyCorp::User",
                        "updateConfiguration": oidc(OIDC_ISSUER),
                    }),
                    expect: Expect::Stores("MyCorp::User"),
                },
            ],
        },
        Row {
            case: "an entity type the create named, carried onto OIDC",
            create: json!({
                "principalEntityType": "MyCorp::User",
                "configuration": cognito(&arn),
            }),
            steps: vec![Step {
                update: json!({ "updateConfiguration": oidc(OIDC_ISSUER) }),
                expect: Expect::Stores("MyCorp::User"),
            }],
        },
        Row {
            // The caller NAMED the value the service would also have defaulted
            // to, which makes it the caller's choice and not a default, so it
            // crosses like any other chosen value.
            case: "the caller names the service's own default itself",
            create: json!({
                "principalEntityType": DEFAULT_COGNITO_PRINCIPAL_ENTITY_TYPE,
                "configuration": cognito(&arn),
            }),
            steps: vec![Step {
                update: json!({ "updateConfiguration": oidc(OIDC_ISSUER) }),
                expect: Expect::Stores(DEFAULT_COGNITO_PRINCIPAL_ENTITY_TYPE),
            }],
        },
        Row {
            // An UPDATE names the member, so from then on the stored value is
            // the caller's and the next update carries it over.
            case: "an update names the entity type, a later update keeps it",
            create: json!({ "configuration": cognito(&arn) }),
            steps: vec![
                Step {
                    update: json!({
                        "principalEntityType": "MyCorp::Staff",
                        "updateConfiguration": cognito(&other_arn),
                    }),
                    expect: Expect::Stores("MyCorp::Staff"),
                },
                Step {
                    update: json!({ "updateConfiguration": oidc(OTHER_OIDC_ISSUER) }),
                    expect: Expect::Stores("MyCorp::Staff"),
                },
            ],
        },
        Row {
            // The other direction: an OIDC source's entity type is always the
            // caller's, so it carries onto a Cognito pool rather than being
            // replaced by the default.
            case: "an OIDC source's entity type, updated to a Cognito pool",
            create: json!({
                "principalEntityType": "MyCorp::Person",
                "configuration": oidc(OIDC_ISSUER),
            }),
            steps: vec![Step {
                update: json!({ "updateConfiguration": cognito(&arn) }),
                expect: Expect::Stores("MyCorp::Person"),
            }],
        },
        Row {
            case: "an OIDC source, updated to another OIDC provider",
            create: json!({
                "principalEntityType": "MyCorp::Person",
                "configuration": oidc(OIDC_ISSUER),
            }),
            steps: vec![Step {
                update: json!({ "updateConfiguration": oidc(OTHER_OIDC_ISSUER) }),
                expect: Expect::Stores("MyCorp::Person"),
            }],
        },
        Row {
            // A longer sequence: the default stays a default across updates that
            // keep the source on a Cognito pool, so the crossing is still
            // refused several writes later.
            case: "the default survives Cognito updates and still cannot cross",
            create: json!({ "configuration": cognito(&arn) }),
            steps: vec![
                Step {
                    update: json!({ "updateConfiguration": cognito(&other_arn) }),
                    expect: Expect::Stores(DEFAULT_COGNITO_PRINCIPAL_ENTITY_TYPE),
                },
                Step {
                    update: json!({ "updateConfiguration": cognito(&arn) }),
                    expect: Expect::Stores(DEFAULT_COGNITO_PRINCIPAL_ENTITY_TYPE),
                },
                Step {
                    update: json!({ "updateConfiguration": oidc(OIDC_ISSUER) }),
                    expect: Expect::Refused,
                },
            ],
        },
    ];

    let store_id = store_with_validation_off(&router).await;
    for row in rows {
        let case = row.case;
        let mut create = row.create.clone();
        create["policyStoreId"] = json!(store_id);
        let created = ok(&router, "CreateIdentitySource", &create).await;
        let source_id = created["identitySourceId"]
            .as_str()
            .expect("identitySourceId is required on the CreateIdentitySource response")
            .to_string();
        let read = json!({ "policyStoreId": store_id, "identitySourceId": source_id });

        for (index, step) in row.steps.iter().enumerate() {
            let before = ok(&router, "GetIdentitySource", &read).await;
            let mut update = step.update.clone();
            update["policyStoreId"] = json!(store_id);
            update["identitySourceId"] = json!(source_id);
            let (status, body) = call(&router, "UpdateIdentitySource", &update).await;

            match step.expect {
                Expect::Refused => {
                    assert_eq!(
                        status, 400,
                        "case {case:?} step {index}: expected HTTP 400, got {status} {body}"
                    );
                    assert_eq!(
                        error_code(&body),
                        "ValidationException",
                        "case {case:?} step {index}: expected a ValidationException, got {body}"
                    );
                    let refused = field_list(&body);
                    assert_eq!(
                        refused.iter().map(|field| field.0.as_str()).collect::<Vec<_>>(),
                        vec![PRINCIPAL_ENTITY_TYPE_POINTER],
                        "case {case:?} step {index}: expected the refusal to name \
                         {PRINCIPAL_ENTITY_TYPE_POINTER}, got {refused:?}"
                    );
                    let after = ok(&router, "GetIdentitySource", &read).await;
                    assert_eq!(
                        after, before,
                        "case {case:?} step {index}: a refused update must change nothing, \
                         expected {before}, got {after}"
                    );
                }
                Expect::Stores(expected) => {
                    assert_eq!(
                        status, 200,
                        "case {case:?} step {index}: expected HTTP 200, got {status} {body}"
                    );
                    let after = ok(&router, "GetIdentitySource", &read).await;
                    assert_eq!(
                        after["principalEntityType"], json!(expected),
                        "case {case:?} step {index}: expected principalEntityType {expected:?}, \
                         got {:?}",
                        after["principalEntityType"]
                    );
                    // The replacement really landed, so the entity type above is
                    // the one stored BESIDE the provider the update named.
                    let expected_arm = arm(&step.update["updateConfiguration"]);
                    assert!(
                        after["configuration"].get(&expected_arm).is_some(),
                        "case {case:?} step {index}: expected the read to report a \
                         {expected_arm:?} configuration, got {:?}",
                        after["configuration"]
                    );
                    let listed =
                        listed_principal_entity_type(&router, &store_id, &source_id).await;
                    assert_eq!(
                        listed, json!(expected),
                        "case {case:?} step {index}: expected the listing to report \
                         principalEntityType {expected:?}, got {listed:?}"
                    );
                }
            }
        }
    }
}

/// RULE (the same one, on the wording): the two writers of the stored member
/// refuse an OIDC provider with no entity type behind it the SAME way — the same
/// status, the same error code, and the same `fieldList` entry naming
/// `principalEntityType` for the same reason — because one rule has one wording
/// wherever it is applied.
#[tokio::test]
async fn both_writers_refuse_an_oidc_source_without_an_entity_type_identically() {
    let router = router();
    let store_id = store_with_validation_off(&router).await;
    let arn = user_pool_arn(
        REGION,
        &crate::harness::user_pool(&router, "both-writers-pool").await,
    );
    let provider = oidc(OIDC_ISSUER);

    // A source holding the service default, for the update half: it took the
    // default because its create named no entity type.
    let created = ok(
        &router,
        "CreateIdentitySource",
        &json!({ "policyStoreId": store_id, "configuration": cognito(&arn) }),
    )
    .await;
    let source_id = created["identitySourceId"]
        .as_str()
        .expect("identitySourceId is required on the CreateIdentitySource response")
        .to_string();

    let (create_status, create_body) = call(
        &router,
        "CreateIdentitySource",
        &json!({ "policyStoreId": store_id, "configuration": provider }),
    )
    .await;
    let (update_status, update_body) = call(
        &router,
        "UpdateIdentitySource",
        &json!({
            "policyStoreId": store_id,
            "identitySourceId": source_id,
            "updateConfiguration": provider,
        }),
    )
    .await;

    assert_eq!(
        create_status, 400,
        "expected the create to refuse an OIDC provider with no entity type, got \
         {create_status} {create_body}"
    );
    assert_eq!(
        update_status, create_status,
        "expected the update to answer HTTP {create_status} as the create does, got \
         {update_status} {update_body}"
    );
    assert_eq!(
        error_code(&create_body),
        "ValidationException",
        "expected a ValidationException from the create, got {create_body}"
    );
    assert_eq!(
        error_code(&update_body),
        error_code(&create_body),
        "expected the update to answer a {} as the create does, got {update_body}",
        error_code(&create_body)
    );
    assert_eq!(
        field_list(&update_body),
        field_list(&create_body),
        "expected both writers to refuse the same member for the same reason, got {:?} from the \
         create and {:?} from the update",
        field_list(&create_body),
        field_list(&update_body)
    );
    assert_eq!(
        field_list(&create_body)
            .iter()
            .map(|field| field.0.as_str())
            .collect::<Vec<_>>(),
        vec![PRINCIPAL_ENTITY_TYPE_POINTER],
        "expected the refusal to name {PRINCIPAL_ENTITY_TYPE_POINTER}, got {:?}",
        field_list(&create_body)
    );
}

/// The subject every token below claims, so the principal entity the service builds out of
/// a stored type carries this entity id.
const SUBJECT: &str = "alice";

/// The action every authorization call below asks about.
const ACTION: (&str, &str) = ("MyCorp::Action", "read");

/// The resource every authorization call below asks about.
const RESOURCE: (&str, &str) = ("MyCorp::Doc", "doc-1");

/// The claim the group-mapping sources below read group membership from — the
/// `groupConfiguration.groupClaim` they were created with.
const GROUP_CLAIM: &str = "groups";

/// The group those tokens claim membership of.
const CLAIMED_GROUP: &str = "engineering";

/// A stored `principalEntityType` Cedar reads, for a row whose subject is some OTHER
/// stored value.
const READABLE_PRINCIPAL_TYPE: &str = "MyCorp::User";

/// A stored group entity type Cedar reads.
const READABLE_GROUP_TYPE: &str = "MyCorp::UserGroup";

/// Stored `principalEntityType` values Cedar will NOT read as an entity type name: a name
/// is a `::`-separated path of Cedar identifiers, each beginning with a letter or `_` and
/// carrying only letters, digits and `_` — the grammar the model spells out as the
/// `pattern` of the sibling member `GroupEntityType`,
/// `^([_a-zA-Z][_a-zA-Z0-9]*::)*[_a-zA-Z][_a-zA-Z0-9]*$`
/// (`smithy_query(query="shape", shape="GroupEntityType,PrincipalEntityType")`).
/// `PrincipalEntityType` itself carries `"pattern": "^.*$"` instead, so every value here
/// is one a write really accepts and a store really holds.
const UNREADABLE_ENTITY_TYPES: [(&str, &str); 5] = [
    ("a space inside the name", "My Principal"),
    ("nothing after the namespace separator", "MyCorp::"),
    ("a segment beginning with a digit", "9Lives::User"),
    ("one colon where the separator is two", "MyCorp:User"),
    ("punctuation no identifier may carry", "MyCorp::User!"),
];

/// Values of the same member Cedar DOES read, so a call against such a store decides: a
/// bare identifier, a namespaced path and a deeper one.
const READABLE_ENTITY_TYPES: [(&str, &str); 3] = [
    ("a bare identifier", "User"),
    ("a namespaced type", READABLE_PRINCIPAL_TYPE),
    ("a deeper namespace path", "MyCorp::Staff::Permanent::User"),
];

/// An OIDC source configuration for [`OIDC_ISSUER`], mapping its group claim to
/// `group_entity_type` where it has one.
fn oidc_mapping_groups(group_entity_type: Option<&str>) -> Value {
    let mut configuration = oidc(OIDC_ISSUER);
    if let Some(group_entity_type) = group_entity_type {
        configuration["openIdConnectConfiguration"]["groupConfiguration"] = json!({
            "groupClaim": GROUP_CLAIM,
            "groupEntityType": group_entity_type,
        });
    }
    configuration
}

/// A store holding ONE identity source that generates principals of
/// `principal_entity_type`, proven to hold that member by a read-back, and the store's id.
async fn store_with_source(
    router: &MultiServiceRouter,
    principal_entity_type: &str,
    configuration: &Value,
) -> String {
    let store_id = store_with_validation_off(router).await;
    let created = ok(
        router,
        "CreateIdentitySource",
        &json!({
            "policyStoreId": store_id,
            "principalEntityType": principal_entity_type,
            "configuration": configuration,
        }),
    )
    .await;
    let source_id = created["identitySourceId"]
        .as_str()
        .expect("identitySourceId is required on the CreateIdentitySource response")
        .to_string();
    let read_back = ok(
        router,
        "GetIdentitySource",
        &json!({ "policyStoreId": store_id, "identitySourceId": source_id }),
    )
    .await;
    assert_eq!(
        read_back["principalEntityType"], json!(principal_entity_type),
        "the store must really hold the entity type an authorization call then reads, \
         expected {principal_entity_type:?}, got {read_back}"
    );
    store_id
}

/// A token the OIDC provider outside this emulator minted for [`SUBJECT`], claiming
/// `groups` where a row's source maps them.
fn presented_token(groups: Option<&[&str]>) -> Value {
    let mut claims = json!({ "iss": OIDC_ISSUER, "sub": SUBJECT, "exp": live() });
    if let Some(groups) = groups {
        claims[GROUP_CLAIM] = json!(groups);
    }
    json!(token(&claims))
}

/// The one triple a row asks about, as each of the two operations that take their principal
/// from a token carries it — they share the entity-store assembly under test, so every row
/// is sent through both.
fn token_requests(
    store: &str,
    access_token: &Value,
    entities: &Value,
) -> [(&'static str, Value); 2] {
    let action = json!({ "actionType": ACTION.0, "actionId": ACTION.1 });
    let resource = json!({ "entityType": RESOURCE.0, "entityId": RESOURCE.1 });
    let mut single = json!({
        "policyStoreId": store,
        "accessToken": access_token,
        "action": action,
        "resource": resource,
    });
    let mut batch = json!({
        "policyStoreId": store,
        "accessToken": access_token,
        "requests": [{ "action": action, "resource": resource }],
    });
    if !entities.is_null() {
        single["entities"] = entities.clone();
        batch["entities"] = entities.clone();
    }
    [
        ("IsAuthorizedWithToken", single),
        ("BatchIsAuthorizedWithToken", batch),
    ]
}

/// The decision and the determining policies one answer carries, whichever of the two
/// outputs it is: a single call reports them at the top level, a batch inside its one
/// result.
fn decided(operation: &str, body: &Value) -> (Value, Value) {
    let answered = if operation == "BatchIsAuthorizedWithToken" {
        &body["results"][0]
    } else {
        body
    };
    (
        answered["decision"].clone(),
        answered["determiningPolicies"].clone(),
    )
}

/// Assert `body` is the modelled server fault for a stored entity type Cedar cannot read:
/// it names which stored value could not be read, no member of the request, and not the
/// value itself — the member that holds it is `@sensitive`.
fn assert_stored_entity_type_fault(
    case: &str,
    operation: &str,
    status: u16,
    body: &Value,
    stored: &str,
) {
    assert_eq!(
        status, 500,
        "case {case:?}: expected {operation} to answer HTTP 500, got {status} with {body}"
    );
    assert_eq!(
        error_code(body),
        "InternalServerException",
        "case {case:?}: expected {operation} to answer an InternalServerException, got {body}"
    );
    assert!(
        field_list(body).is_empty(),
        "case {case:?}: a fault in stored state names no request member, got {:?} from \
         {operation}",
        field_list(body)
    );
    let message = fault_message(body);
    assert!(
        message.contains("generates principals of")
            && message.contains("not a valid Cedar entity type"),
        "case {case:?}: expected {operation} to report that the entity type the source \
         generates principals of cannot be read, got {message:?}"
    );
    assert!(
        !message.contains(stored),
        "case {case:?}: the stored entity type is sensitive, so {operation} must not report \
         its value, got {message:?}"
    );
}

/// Assert `body` is a decision computed for the principal the stored entity type and the
/// token's subject name together, determined by `determining`.
fn assert_decided_for(
    case: &str,
    operation: &str,
    status: u16,
    body: &Value,
    entity_type: &str,
    determining: &str,
) {
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to decide, got {status} with {body}"
    );
    let (decision, policies) = decided(operation, body);
    assert_eq!(
        decision,
        json!("ALLOW"),
        "case {case:?}: expected {operation} to report ALLOW, got {body}"
    );
    assert_eq!(
        policies,
        json!([{ "policyId": determining }]),
        "case {case:?}: expected {operation} to be determined by {determining:?}, got {body}"
    );
    assert_eq!(
        body["principal"],
        json!({ "entityType": entity_type, "entityId": SUBJECT }),
        "case {case:?}: expected {operation} to report the principal the stored entity type \
         names, got {body}"
    );
}

/// RULE: the Cedar an authorization call evaluates that the SERVICE built out of its own
/// persisted configuration — the principal entity whose type is the identity source's
/// stored `principalEntityType` — is service-side state no request member carries, so a
/// stored value Cedar cannot read as an entity type name answers the modelled
/// `InternalServerException` and names no member of the request; a stored value Cedar reads
/// decides the call.
///
/// The rows differ along what the rule generalises over: which part of Cedar's entity-type
/// grammar the stored value breaks, whether it breaks it at all, how deep a readable path
/// is, which `entities` member the request carried (none at all, the modelled `entityList`
/// arm, the `cedarJson` arm), and which of the two operations that take their principal
/// from a token is called.
#[tokio::test]
async fn a_stored_principal_entity_type_cedar_cannot_read_is_a_server_fault() {
    let router = router();
    // The `entities` member the rows cycle through, so no row's answer can depend on the
    // caller having sent one: the first is the shape the report was filed for, a request
    // with no `entities` member at all.
    let slices = [
        Value::Null,
        json!({
            "entityList": [
                { "identifier": { "entityType": RESOURCE.0, "entityId": RESOURCE.1 } },
            ],
        }),
        json!({
            "cedarJson": json!([{
                "uid": { "type": RESOURCE.0, "id": RESOURCE.1 },
                "attrs": {},
                "parents": [],
            }])
            .to_string(),
        }),
    ];

    for (index, (case, entity_type)) in UNREADABLE_ENTITY_TYPES.iter().enumerate() {
        let store = store_with_source(&router, entity_type, &oidc(OIDC_ISSUER)).await;
        let entities = slices[index % slices.len()].clone();
        for (operation, request) in token_requests(&store, &presented_token(None), &entities) {
            let (status, body) = call(&router, operation, &request).await;
            assert_stored_entity_type_fault(case, operation, status, &body, entity_type);
        }
    }

    for (case, entity_type) in READABLE_ENTITY_TYPES {
        let store = store_with_source(&router, entity_type, &oidc(OIDC_ISSUER)).await;
        let permit = policy(
            &router,
            &store,
            format!(
                "permit(principal == {entity_type}::\"{SUBJECT}\", \
                 action == {}::\"{}\", resource == {}::\"{}\");",
                ACTION.0, ACTION.1, RESOURCE.0, RESOURCE.1
            ),
        )
        .await;
        for (operation, request) in token_requests(&store, &presented_token(None), &Value::Null) {
            let (status, body) = call(&router, operation, &request).await;
            assert_decided_for(case, operation, status, &body, entity_type, &permit);
        }
    }
}

/// RULE (the same one, where the source also maps GROUPS): the entities such a call builds
/// out of the stored source are the principal's and one per group the token claims, so an
/// unreadable stored `principalEntityType` is the same fault whatever else the source
/// configures — and a source whose stored types Cedar reads decides the call over the group
/// entities the service really built, which is how the two answers stay distinguishable.
///
/// A group entity type Cedar cannot read has no row here because it is not reachable: the
/// model gives `GroupEntityType` the entity-type grammar as its `pattern`
/// (`smithy_query(query="shape", shape="GroupEntityType")`), so every writer that takes one
/// refuses it at the boundary.
#[tokio::test]
async fn a_source_that_maps_groups_faults_on_its_unreadable_principal_entity_type() {
    let router = router();
    let (unreadable_case, unreadable_type) = UNREADABLE_ENTITY_TYPES[0];
    let store = store_with_source(
        &router,
        unreadable_type,
        &oidc_mapping_groups(Some(READABLE_GROUP_TYPE)),
    )
    .await;

    // The token claims a group, so the service builds a principal entity of the stored type
    // AND one entity per group it is in.
    for (operation, request) in token_requests(
        &store,
        &presented_token(Some(&[CLAIMED_GROUP])),
        &Value::Null,
    ) {
        let (status, body) = call(&router, operation, &request).await;
        assert_stored_entity_type_fault(
            unreadable_case,
            operation,
            status,
            &body,
            unreadable_type,
        );
    }

    // A readable principal type under the same group mapping: the group entity really joins
    // the slice, so a policy written over the group is what determines the call.
    let group_store = store_with_source(
        &router,
        READABLE_PRINCIPAL_TYPE,
        &oidc_mapping_groups(Some(READABLE_GROUP_TYPE)),
    )
    .await;
    let group_permit = policy(
        &router,
        &group_store,
        format!(
            "permit(principal in {READABLE_GROUP_TYPE}::\"{CLAIMED_GROUP}\", \
             action == {}::\"{}\", resource == {}::\"{}\");",
            ACTION.0, ACTION.1, RESOURCE.0, RESOURCE.1
        ),
    )
    .await;
    for (operation, request) in token_requests(
        &group_store,
        &presented_token(Some(&[CLAIMED_GROUP])),
        &Value::Null,
    ) {
        let (status, body) = call(&router, operation, &request).await;
        assert_decided_for(
            "a group of a readable type decides the call",
            operation,
            status,
            &body,
            READABLE_PRINCIPAL_TYPE,
            &group_permit,
        );
    }
}

/// RULE (the other arm of the same split): an entity type the CALLER supplied in `entities`
/// is a member of the request, so a value Cedar cannot read there stays the modelled 400
/// `ValidationException` naming that member — the fault arm above is for stored state
/// alone.
#[tokio::test]
async fn an_entity_type_the_caller_supplied_still_refuses_the_entities_member() {
    let router = router();
    let store = store_with_source(&router, READABLE_PRINCIPAL_TYPE, &oidc(OIDC_ISSUER)).await;
    let rows: Vec<(&str, Value)> = vec![
        (
            "an unreadable entity type in the modelled entityList arm",
            json!({
                "entityList": [
                    { "identifier": { "entityType": "My Resource", "entityId": "r1" } },
                ],
            }),
        ),
        (
            "an unreadable entity type in the cedarJson arm",
            json!({
                "cedarJson": json!([{
                    "uid": { "type": "My Resource", "id": "r1" },
                    "attrs": {},
                    "parents": [],
                }])
                .to_string(),
            }),
        ),
    ];

    for (case, entities) in rows {
        for (operation, request) in token_requests(&store, &presented_token(None), &entities) {
            let (status, body) = call(&router, operation, &request).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected {operation} to refuse the caller's member with HTTP \
                 400, got {status} with {body}"
            );
            assert_eq!(
                error_code(&body),
                "ValidationException",
                "case {case:?}: expected {operation} to answer a ValidationException, got \
                 {body}"
            );
            let refused = field_list(&body);
            assert!(
                refused
                    .iter()
                    .any(|(path, _)| path.starts_with("/entities")),
                "case {case:?}: expected {operation} to name the entities member the caller \
                 sent, got {refused:?}"
            );
        }
    }
}
