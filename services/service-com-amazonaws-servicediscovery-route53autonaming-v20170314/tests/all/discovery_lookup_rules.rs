// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the three rules the Cloud Map DATA PLANE (`DiscoverInstances` and
//! `DiscoverInstancesRevision`, the two operations the model hosts on the `data-` endpoint)
//! answers a lookup by, over the wire through `MultiServiceRouter::dispatch`.
//!
//! 1. A `ServiceName` the resolved namespace does not hold is a lookup that found NOTHING,
//!    not a refusal: the instance set registered under that name is empty and its revision
//!    is the one a service starts at, so `DiscoverInstances` answers HTTP 200 with
//!    `Instances` `[]` and `InstancesRevision` 0, and `DiscoverInstancesRevision` answers
//!    the same revision. The NAMESPACE is the one reference these reads refuse: a
//!    `NamespaceName` that resolves to nothing is `NamespaceNotFound`.
//! 2. A member carrying an Amazon Web Services account id (`AWSAccountId`, which in this
//!    model is `OwnerAccount` on the two discovery reads and on `GetOperation`) names an
//!    account only when it is twelve decimal digits; a value of the declared width that is
//!    not is refused as invalid input with one fixed sentence, while a value of another
//!    width is refused by the `@length` the model declares, in the counted envelope.
//! 3. A `@pattern` clause quotes the expression this service PUBLISHES for the member's
//!    shape: the model's text without the whole-value `^`…`$` pair where what that pair
//!    encloses carries an anchor of its own (the service name, whose own look-ahead bounds
//!    its length and whose branches anchor themselves), and the model's text as declared
//!    where it does not (the namespace names, whose expressions anchor nothing).
//!
//! The harness (`emulator`, `call`, `ok`, `refusal`, `failure`, `namespace`,
//! `dns_namespace`, `service`) is the one `cloud_map_core` defines.

use serde_json::{json, Value};

use crate::cloud_map_core::{
    call, dns_namespace, emulator, failure, namespace, ok, refusal, service,
};

/// The one error this model declares for a bad request, which the service's main endpoint
/// and this service's own handlers refuse one with.
const INVALID_INPUT: &str = "InvalidInput";

/// The error code AWS's generic request-validation layer in front of the data endpoint
/// refuses a request outside a modelled constraint with; this model declares no such shape.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The sentence a member carrying an account id that is not twelve digits is refused with.
/// Fixed for the class: it echoes neither the value nor the member.
const INVALID_ACCOUNT_ID: &str = "Invalid AWS account ID format. Expected 12 digits.";

/// The digits an account id carries (`AWSAccountId` is `@length` 12..12:
/// `smithy_query(query="shape", shape="AWSAccountId")`).
const ACCOUNT_ID_DIGITS: usize = 12;

/// The expression this service publishes for `ServiceName`: the model's text
/// (`smithy_query(query="shape", shape="ServiceName")`) without the whole-value pair the
/// model wrapped it in.
const SERVICE_NAME_PATTERN: &str =
    r"((?=^.{1,127}$)^([a-zA-Z0-9_][a-zA-Z0-9-_]{0,61}[a-zA-Z0-9_]|[a-zA-Z0-9])(\.([a-zA-Z0-9_][a-zA-Z0-9-_]{0,61}[a-zA-Z0-9_]|[a-zA-Z0-9]))*$)|(^\.$)";

/// The expression the model declares on `NamespaceName`, the shape the discovery reads take
/// their namespace reference at (`smithy_query(query="shape", shape="NamespaceName")`),
/// which anchors nothing of its own and is published as declared.
const NAMESPACE_NAME_PATTERN: &str = "^[!-~]{1,1024}$";

/// The same for `NamespaceNameHttp` (`CreateHttpNamespace$Name`) and
/// `NamespaceNamePrivate` (`CreatePrivateDnsNamespace$Name`):
/// `smithy_query(query="shape", shape="NamespaceNameHttp,NamespaceNamePrivate")`. The
/// look-ahead each opens with reserves the `arn:` prefix and carries no anchor.
const HTTP_NAME_PATTERN: &str = "^(?!arn:)[!-~]{1,1024}$";
const PRIVATE_NAME_PATTERN: &str = "^(?!arn:)[!-~]{1,253}$";

/// The counted envelope over ONE clause, as the framework words it.
fn one_violation(submitted: &str, path: &str, requirement: &str) -> String {
    format!(
        "1 validation error detected: Value '{submitted}' at '{path}' failed to satisfy \
         constraint: {requirement}"
    )
}

/// The requirement a `@pattern` states, quoting the expression the service publishes.
fn pattern_requirement(pattern: &str) -> String {
    format!("Member must satisfy regular expression pattern: {pattern}")
}

/// A dotted name of `length` characters whose labels the service-name grammar admits:
/// labels of 60 characters, well inside the 63 a label allows.
fn dotted_name_of(length: usize) -> String {
    let mut name = String::new();
    while name.len() < length {
        if !name.is_empty() {
            name.push('.');
        }
        let room = length - name.len();
        name.push_str(&"a".repeat(room.min(60)));
    }
    name
}

/// RULE 1: a service name the namespace does not hold is answered as an empty lookup by both
/// discovery reads, and the two agree.
///
/// The rows differ along what the rule generalises over: the KIND of namespace the name is
/// looked up in (an API-only namespace and a public DNS one), and the FORM the unregistered
/// name takes — a plain name, a dotted one, a single character, the bare dot the expression
/// admits as its own branch, a name at the 127 characters its look-ahead bounds, a name
/// shaped like a resource id, a name a service in ANOTHER namespace carries, and the name of
/// a service that was deleted. The last block is the positive control: the registered
/// service in the same namespace still answers with its own instances and revision.
#[tokio::test]
async fn an_unregistered_service_name_is_discovered_as_an_empty_instance_set() {
    let router = emulator();
    let (_, http_id) = namespace(&router, "empty-lookup-ns").await;
    let dns_id = dns_namespace(&router, "empty-lookup-dns").await;
    // The name a service carries in the OTHER namespace, so a row can ask for it where it
    // is not registered.
    service(&router, &dns_id, "elsewhere-svc").await;
    // A service created and then deleted, whose name the namespace no longer holds.
    let deleted = service(&router, &http_id, "deleted-svc").await;
    ok(&router, "DeleteService", json!({ "Id": deleted })).await;
    // The service that IS registered, with one instance, so the empty answers below cannot
    // be a reader that stopped computing.
    let registered = service(&router, &http_id, "registered-svc").await;
    ok(
        &router,
        "RegisterInstance",
        json!({
            "ServiceId": registered,
            "InstanceId": "i-1",
            "Attributes": { "AWS_INSTANCE_IPV4": "10.0.0.1" },
        }),
    )
    .await;

    // (case, the unregistered service name)
    let unregistered: Vec<(&str, String)> = vec![
        ("a plain name nothing created", "no-such-svc".to_string()),
        ("a dotted name nothing created", "no.such.svc".to_string()),
        ("a single-character name", "x".to_string()),
        ("the bare dot the expression admits", ".".to_string()),
        (
            "a name at the length the expression bounds",
            dotted_name_of(127),
        ),
        (
            "a name shaped like a service id",
            "srv-0000000000000000".to_string(),
        ),
        (
            "a name a service in another namespace carries",
            "elsewhere-svc".to_string(),
        ),
        ("the name of a deleted service", "deleted-svc".to_string()),
    ];

    for namespace_name in ["empty-lookup-ns", "empty-lookup-dns.example.com"] {
        for (case, service_name) in &unregistered {
            let request = json!({ "NamespaceName": namespace_name, "ServiceName": service_name });
            let (status, answer) = call(&router, "DiscoverInstances", request.clone()).await;
            assert_eq!(
                status, 200,
                "case {case:?} in {namespace_name}: an unregistered name is a lookup that \
                 found nothing, got {status}: {answer}"
            );
            assert_eq!(
                (&answer["Instances"], &answer["InstancesRevision"]),
                (&json!([]), &json!(0)),
                "case {case:?} in {namespace_name}: expected no instances and revision 0, got \
                 {answer}"
            );

            let revision = ok(&router, "DiscoverInstancesRevision", request.clone()).await;
            assert_eq!(
                revision["InstancesRevision"], answer["InstancesRevision"],
                "case {case:?} in {namespace_name}: both reads report one revision, got \
                 {revision} and {answer}"
            );
        }
    }

    // The positive control: the name that IS registered answers from the store.
    let found = ok(
        &router,
        "DiscoverInstances",
        json!({ "NamespaceName": "empty-lookup-ns", "ServiceName": "registered-svc" }),
    )
    .await;
    assert_eq!(
        (
            found["Instances"][0]["InstanceId"].clone(),
            found["InstancesRevision"].clone()
        ),
        (json!("i-1"), json!(1)),
        "the registered service answers with its instance and its own revision, got {found}"
    );
}

/// RULE 1, the other half: the NAMESPACE reference is the one these reads refuse, whatever
/// the service name beside it is — so the empty answer above is about the service name alone.
///
/// The rows differ along the form the unresolvable namespace name takes (a name nothing
/// created, a namespace id, a service name in the namespace slot) and along whether the
/// service name beside it names a stored service.
#[tokio::test]
async fn an_unresolvable_namespace_name_is_refused_by_both_discovery_reads() {
    let router = emulator();
    let (_, namespace_id) = namespace(&router, "refused-ns").await;
    service(&router, &namespace_id, "refused-svc").await;

    // (case, the namespace reference)
    let unresolvable: Vec<(&str, String)> = vec![
        ("a name nothing created", "no-such-ns".to_string()),
        ("the namespace id instead of its name", namespace_id.clone()),
        (
            "a service name in the namespace slot",
            "refused-svc".to_string(),
        ),
    ];

    for (case, namespace_name) in unresolvable {
        for service_name in ["refused-svc", "no-such-svc"] {
            for operation in ["DiscoverInstances", "DiscoverInstancesRevision"] {
                let (status, code) = failure(
                    &router,
                    operation,
                    json!({ "NamespaceName": namespace_name, "ServiceName": service_name }),
                )
                .await;
                assert_eq!(
                    (status, code.as_str()),
                    (400, "NamespaceNotFound"),
                    "case {case:?} on {operation} with ServiceName {service_name}: expected 400 \
                     NamespaceNotFound, got {status} {code}"
                );
            }
        }
    }
}

/// RULE 2: an account-id member is twelve DECIMAL DIGITS — a value of the declared width
/// that is not is refused as invalid input with the one fixed sentence, wherever the model
/// carries such a member; a value of another width is refused by the `@length` the model
/// declares, in the counted envelope, under the code the endpoint serving it names.
///
/// The rows differ along what the rule generalises over: every member of this model that
/// carries an account id (`OwnerAccount` on the two discovery reads and on `GetOperation`,
/// which sit on the two different endpoints), the WAY the value leaves the form (letters,
/// punctuation, whitespace, a sign, a digit run of the wrong width — one short of the width
/// and one past it), and the values the form DOES admit, which are served.
#[tokio::test]
async fn an_owner_account_that_is_not_twelve_digits_is_refused() {
    let router = emulator();
    let (operation_id, namespace_id) = namespace(&router, "account-ns").await;
    service(&router, &namespace_id, "account-svc").await;

    /// The request each operation is called with, with `OwnerAccount` left to the row.
    fn request(operation: &str, operation_id: &str, owner: &Value) -> Value {
        let mut body = match operation {
            "GetOperation" => json!({ "OperationId": operation_id }),
            _ => json!({ "NamespaceName": "account-ns", "ServiceName": "account-svc" }),
        };
        body["OwnerAccount"] = owner.clone();
        body
    }

    // The code each operation's constraint refusals travel under: the discovery reads are
    // fronted by the generic validation layer, `GetOperation` by the service itself.
    let endpoints: [(&str, &str); 3] = [
        ("DiscoverInstances", VALIDATION_EXCEPTION),
        ("DiscoverInstancesRevision", VALIDATION_EXCEPTION),
        ("GetOperation", INVALID_INPUT),
    ];

    // (case, a value of the declared width that names no account)
    let malformed: Vec<(&str, String)> = vec![
        ("letters where digits belong", "12345678901a".to_string()),
        ("letters throughout", "abcdefghijkl".to_string()),
        ("punctuation inside the run", "0000-0000000".to_string()),
        ("spaces padding a short run", "   123456789".to_string()),
        ("a signed number", "-00000000001".to_string()),
        ("a decimal point", "1234567890.1".to_string()),
        ("digits of another script", "１２３４５６７８９０１２".to_string()),
    ];

    for (case, owner) in &malformed {
        assert_eq!(
            owner.chars().count(),
            ACCOUNT_ID_DIGITS,
            "case {case:?}: the row must be of the declared width to reach the format check, \
             got {owner:?}"
        );
        for (operation, _) in endpoints {
            let (status, code, message) = refusal(
                &router,
                operation,
                request(operation, &operation_id, &json!(owner)),
            )
            .await;
            assert_eq!(
                (status, code.as_str(), message.as_deref()),
                (400, INVALID_INPUT, Some(INVALID_ACCOUNT_ID)),
                "case {case:?} on {operation}: expected 400 {INVALID_INPUT} \
                 {INVALID_ACCOUNT_ID:?}, got {status} {code} {message:?}"
            );
        }
    }

    // A width the model's `@length` excludes is that constraint's refusal, in the counted
    // envelope, under the code the endpoint names: one short of the width and one past it.
    for (case, owner) in [
        ("one digit short of the width", "1".repeat(ACCOUNT_ID_DIGITS - 1)),
        ("one digit past the width", "1".repeat(ACCOUNT_ID_DIGITS + 1)),
    ] {
        let requirement = if owner.len() < ACCOUNT_ID_DIGITS {
            format!("Member must have length greater than or equal to {ACCOUNT_ID_DIGITS}")
        } else {
            format!("Member must have length less than or equal to {ACCOUNT_ID_DIGITS}")
        };
        for (operation, expected_code) in endpoints {
            let (status, code, message) = refusal(
                &router,
                operation,
                request(operation, &operation_id, &json!(owner)),
            )
            .await;
            assert_eq!(
                (status, code.as_str(), message.as_deref()),
                (
                    400,
                    expected_code,
                    Some(one_violation(&owner, "ownerAccount", &requirement).as_str())
                ),
                "case {case:?} on {operation}: expected the declared length refusal, got \
                 {status} {code} {message:?}"
            );
        }
    }

    // The values the form admits are served: this emulator's own account, the all-zero id
    // and an id of another account, which this one-account emulator answers from its own
    // records.
    for (case, owner) in [
        ("this emulator's account", engine::EMULATOR_ACCOUNT_ID.to_string()),
        ("the all-zero account id", "0".repeat(ACCOUNT_ID_DIGITS)),
        ("another account's id", "987654321098".to_string()),
    ] {
        for (operation, _) in endpoints {
            let (status, answer) = call(
                &router,
                operation,
                request(operation, &operation_id, &json!(owner)),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?} on {operation}: a well-formed account id is served, got {status}: \
                 {answer}"
            );
        }
    }

    // A request that names no owner at all is served too: the member is optional.
    for (operation, _) in endpoints {
        let body = match operation {
            "GetOperation" => json!({ "OperationId": operation_id }),
            _ => json!({ "NamespaceName": "account-ns", "ServiceName": "account-svc" }),
        };
        let (status, answer) = call(&router, operation, body).await;
        assert_eq!(
            status, 200,
            "{operation} with no OwnerAccount is served, got {status}: {answer}"
        );
    }
}

/// RULE 3: a `@pattern` clause quotes the expression this service publishes for the member's
/// SHAPE — the model's text less the whole-value pair where what the pair encloses anchors
/// something itself, and the model's text as declared where it does not.
///
/// The rows differ along what the rule generalises over: which shape carried the value (the
/// service name, which is published without the pair, and three namespace-name shapes, which
/// are published as declared), which operation and endpoint it reached (both discovery reads
/// and three control-plane creates, so the clause cannot depend on the code it travels
/// under), and the WAY the value leaves the expression (a character the grammar excludes, a
/// label edge it reserves, a run past the length the expression itself bounds, the reserved
/// `arn:` prefix, and the empty value).
#[tokio::test]
async fn a_pattern_clause_quotes_the_expression_this_service_publishes() {
    let router = emulator();
    let (_, namespace_id) = namespace(&router, "published-ns").await;
    service(&router, &namespace_id, "published-svc").await;

    /// A discovery request for that namespace and service, with one member replaced.
    fn discover(member: &str, value: &str) -> Value {
        let mut body = json!({ "NamespaceName": "published-ns", "ServiceName": "published-svc" });
        body[member] = json!(value);
        body
    }

    let over_long_service_name = dotted_name_of(128);

    // (case, operation, the request, the value the clause echoes, the member path it names,
    //  the expression it quotes, the code the refusal travels under)
    let rows: Vec<(&str, &str, Value, &str, &str, &str, &str)> = vec![
        (
            "a service name carrying a space, at the data endpoint",
            "DiscoverInstances",
            discover("ServiceName", "two words"),
            "two words",
            "serviceName",
            SERVICE_NAME_PATTERN,
            VALIDATION_EXCEPTION,
        ),
        (
            "a service name carrying a space, on the revision read",
            "DiscoverInstancesRevision",
            discover("ServiceName", "two words"),
            "two words",
            "serviceName",
            SERVICE_NAME_PATTERN,
            VALIDATION_EXCEPTION,
        ),
        (
            "a service name past the length its own look-ahead bounds",
            "DiscoverInstancesRevision",
            discover("ServiceName", &over_long_service_name),
            over_long_service_name.as_str(),
            "serviceName",
            SERVICE_NAME_PATTERN,
            VALIDATION_EXCEPTION,
        ),
        (
            "a service name opening at a label edge the grammar reserves",
            "DiscoverInstances",
            discover("ServiceName", "-leading"),
            "-leading",
            "serviceName",
            SERVICE_NAME_PATTERN,
            VALIDATION_EXCEPTION,
        ),
        (
            "the empty service name",
            "DiscoverInstances",
            discover("ServiceName", ""),
            "",
            "serviceName",
            SERVICE_NAME_PATTERN,
            VALIDATION_EXCEPTION,
        ),
        (
            // The same shape through a control-plane create: what is published belongs to
            // the shape, so the clause is the same under this model's own error code.
            "a service name carrying a space, through CreateService",
            "CreateService",
            json!({ "Name": "two words", "NamespaceId": namespace_id }),
            "two words",
            "name",
            SERVICE_NAME_PATTERN,
            INVALID_INPUT,
        ),
        (
            "a namespace name carrying a space, at the data endpoint",
            "DiscoverInstances",
            discover("NamespaceName", "has a space"),
            "has a space",
            "namespaceName",
            NAMESPACE_NAME_PATTERN,
            VALIDATION_EXCEPTION,
        ),
        (
            "the empty namespace name, on the revision read",
            "DiscoverInstancesRevision",
            discover("NamespaceName", ""),
            "",
            "namespaceName",
            NAMESPACE_NAME_PATTERN,
            VALIDATION_EXCEPTION,
        ),
        (
            "an HTTP namespace name carrying the prefix its expression reserves",
            "CreateHttpNamespace",
            json!({ "Name": "arn:aws:iam::000000000000:role/example" }),
            "arn:aws:iam::000000000000:role/example",
            "name",
            HTTP_NAME_PATTERN,
            INVALID_INPUT,
        ),
        (
            "a private DNS namespace name carrying a space",
            "CreatePrivateDnsNamespace",
            json!({ "Name": "has a space.internal", "Vpc": "vpc-0a1b2c3d" }),
            "has a space.internal",
            "name",
            PRIVATE_NAME_PATTERN,
            INVALID_INPUT,
        ),
    ];

    for (case, operation, body, submitted, path, pattern, expected_code) in rows {
        let expected = one_violation(submitted, path, &pattern_requirement(pattern));
        let (status, code, message) = refusal(&router, operation, body.clone()).await;
        assert_eq!(
            (status, code.as_str()),
            (400, expected_code),
            "case {case:?} on {operation}: expected 400 {expected_code}, got {status} {code} \
             {message:?}"
        );
        assert_eq!(
            message.as_deref(),
            Some(expected.as_str()),
            "case {case:?} on {operation}: expected {expected:?}, got {message:?}"
        );
    }
}

/// RULE 3, stated the other way round: the expression the clause quotes for the service name
/// is exactly the model's own text with its outer `^`…`$` pair removed, and the one for a
/// namespace name is the model's text untouched — read out of the message a refusal carries,
/// the way a client that pre-validates names locally reads it.
#[tokio::test]
async fn the_quoted_expression_is_the_model_text_minus_the_pair_it_wraps() {
    let router = emulator();
    namespace(&router, "quoted-ns").await;

    // The model's own trait text for `ServiceName`, from
    // `smithy_query(query="shape", shape="ServiceName")`.
    let declared_service_name = format!("^{SERVICE_NAME_PATTERN}$");

    // (case, the request, the member the clause names, the model's text, whether the pair
    //  is dropped)
    let rows: Vec<(&str, Value, &str, &str, bool)> = vec![
        (
            "the service name, whose enclosed expression anchors itself",
            json!({ "NamespaceName": "quoted-ns", "ServiceName": "two words" }),
            "serviceName",
            declared_service_name.as_str(),
            true,
        ),
        (
            "the namespace name, whose expression anchors nothing",
            json!({ "NamespaceName": "has a space", "ServiceName": "quoted-svc" }),
            "namespaceName",
            NAMESPACE_NAME_PATTERN,
            false,
        ),
    ];

    for (case, body, path, declared, pair_dropped) in rows {
        let (_, _, message) = refusal(&router, "DiscoverInstances", body).await;
        let message = message.unwrap_or_default();
        let quoted = message
            .split_once("Member must satisfy regular expression pattern: ")
            .map(|(_, tail)| tail.to_string())
            .unwrap_or_else(|| panic!("case {case:?}: expected a quoted expression, got {message:?}"));
        let expected = if pair_dropped {
            declared
                .strip_prefix('^')
                .and_then(|text| text.strip_suffix('$'))
                .unwrap_or(declared)
                .to_string()
        } else {
            declared.to_string()
        };
        assert_eq!(
            quoted, expected,
            "case {case:?} at {path}: expected the published expression {expected:?}, got \
             {quoted:?}"
        );
    }
}
