// SPDX-License-Identifier: CC0-1.0

//! Replacing an `AWS::SecretsManager::Secret` whose create-only `Name` an update changes.
//!
//! RULE under test: **an update that asks a resource for a value one of its create-only
//! properties cannot take REPLACES that resource, and CloudFormation records the replacement
//! against the SAME logical id in the UPDATE vocabulary — an `UPDATE_IN_PROGRESS` event whose
//! `ResourceStatusReason` is the fixed sentence `Requested update requires the creation of a new
//! physical resource; hence creating one.`, then an `UPDATE_COMPLETE` event naming the NEW
//! physical id, and never the `CREATE_*` statuses a resource the stack did not have reports —
//! after which what becomes of the OLD physical resource is that resource's own
//! `UpdateReplacePolicy`: under `Retain` nothing at all is asked of the owning service, the one
//! delete-family event for the logical id is `DELETE_SKIPPED` naming the old physical id, and the
//! old resource goes on serving its own clients (the stack's later deletion included); under any
//! other value, and under none, the owning service deletes it and the event stream says so.**
//!
//! Two crates have to agree for the rule to hold — CloudFormation decides the vocabulary and
//! whether a delete is issued at all, and AWS Secrets Manager is the service that holds the
//! secret and its versions — so the suite lives here rather than in either of them. A secret is
//! the sharpest case for the retention half: its ARN ends in six characters that service draws
//! per secret, so the old handle cannot be recomputed, and the material behind it is exactly what
//! `UpdateReplacePolicy: Retain` exists to preserve.
//!
//! Without the rule a client cannot tell a replacement from a first create (no event carries the
//! replacement reason, and no `UPDATE_COMPLETE` carries the new handle), and the credential
//! material the attribute was written to keep is destroyed while the event stream reports a
//! completed delete rather than a skipped one.
//!
//! The rows differ along what the rule generalises over: the `UpdateReplacePolicy` the
//! declaration carries (`Retain`, `Delete`, and a declaration stating none, whose documented
//! default is to delete), and whether an IN-PLACE update of the same resource ran first — so the
//! attribute and the vocabulary are read off a record a previous update had already rewritten,
//! and the retained secret is asserted to carry the material that in-place update left on it
//! rather than the one it was created with.
//!
//! Every assertion is a client's: the stack through `DescribeStacks` and `DescribeStackEvents`
//! (paged, as a client's paginator reads it), and both secrets through Secrets Manager's own
//! wire.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML element readers this crate writes ONCE
// (`tests/all/query_wire.rs`).
use crate::query_wire::{form_encode, members_of, opt_element, outputs_of};

/// The Region every call here is signed for and addressed in.
const REGION: &str = "us-west-2";

/// The CloudFormation API version an awsQuery body carries.
const CLOUDFORMATION_VERSION: &str = "2010-05-15";

/// The logical id the secret is declared under, and the template parameters its properties read:
/// a parameter is what makes each revision a change of the stack's INPUT rather than of its
/// template, which is how a client renames a resource in practice.
const LOGICAL_ID: &str = "Secret";
const NAME_PARAMETER: &str = "SecretNameParam";
const DESCRIPTION_PARAMETER: &str = "SecretDescriptionParam";
const VALUE_PARAMETER: &str = "SecretValueParam";

/// The output the stack publishes the secret's handle under: `Ref` on the resource, which "returns
/// the ARN of the secret".
const HANDLE_OUTPUT: &str = "SecretArn";

/// The fixed `ResourceStatusReason` CloudFormation records on the `UPDATE_IN_PROGRESS` event that
/// opens the creation of a resource an update REPLACES. Written out rather than read off a crate
/// constant: it is a sentence a client scans the event stream for, so a literal is what catches it
/// being worded differently.
const REPLACEMENT_REASON: &str =
    "Requested update requires the creation of a new physical resource; hence creating one.";

/// The two `UpdateReplacePolicy` values a row states, spelled as a template author writes them.
const RETAIN: &str = "Retain";
const DELETE: &str = "Delete";

/// The statuses this suite reads off the wire, as `StackStatus` and `ResourceStatus` spell them.
const IN_FLIGHT_SUFFIX: &str = "_IN_PROGRESS";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const UPDATE_IN_PROGRESS: &str = "UPDATE_IN_PROGRESS";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";
const DELETE_SKIPPED: &str = "DELETE_SKIPPED";

/// The prefixes the create and delete families of `ResourceStatus` share.
const CREATE_FAMILY: &str = "CREATE_";
const DELETE_FAMILY: &str = "DELETE_";

/// The staging label Secrets Manager keeps on the version a plain `GetSecretValue` answers with.
const CURRENT_STAGE: &str = "AWSCURRENT";

/// How long a poll waits for a stack to reach a terminal status, and how often it looks. The
/// deadline is far longer than the span this emulator gives a stack's transitions, so a loaded
/// host cannot fail a case: what is waited FOR is the status appearing, never a length of time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);
const SETTLE_POLL: Duration = Duration::from_millis(50);

/// CloudFormation and AWS Secrets Manager over ONE shared engine, as `core/router/src/lib.rs`
/// mounts them — so the secrets a stack creates are the secrets this suite's own calls reach.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header scoped to `service` in [`REGION`], which is what routes the
/// request and what each handler reads its Region from. The signature is never checked: this
/// router runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

/// One request member, as the pair [`cloudformation`] takes.
fn member(key: &str, value: &str) -> (String, String) {
    (key.to_string(), value.to_string())
}

/// One CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(String, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={CLOUDFORMATION_VERSION}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (
        status,
        String::from_utf8_lossy(response.into_body().as_ref()).to_string(),
    )
}

/// One AWS Secrets Manager operation over its awsJson1_1 wire.
async fn secretsmanager(
    router: &MultiServiceRouter,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("secretsmanager.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("secretsmanager.{operation}"))
        .header("authorization", authorization("secretsmanager"))
        .body(Bytes::from(request.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// The three `Parameters` members every revision carries, indexed from 1 as an AWS SDK sends
/// them.
fn parameters(name: &str, description: &str, value: &str) -> Vec<(String, String)> {
    [
        (NAME_PARAMETER, name),
        (DESCRIPTION_PARAMETER, description),
        (VALUE_PARAMETER, value),
    ]
    .iter()
    .enumerate()
    .flat_map(|(index, (key, value))| {
        let position = index + 1;
        [
            member(&format!("Parameters.member.{position}.ParameterKey"), key),
            member(
                &format!("Parameters.member.{position}.ParameterValue"),
                value,
            ),
        ]
    })
    .collect()
}

/// The template every revision deploys: the secret named, described and valued by the three
/// parameters, carrying `policy` as its `UpdateReplacePolicy` when the row declares one.
///
/// `Name` is create-only — Secrets Manager publishes no call that renames a secret — so a revision
/// asking for another name asks for a resource the one that exists cannot become.
fn template(policy: Option<&str>) -> String {
    let mut declaration = json!({
        "Type": "AWS::SecretsManager::Secret",
        "Properties": {
            "Name": {"Ref": NAME_PARAMETER},
            "Description": {"Ref": DESCRIPTION_PARAMETER},
            "SecretString": {"Ref": VALUE_PARAMETER},
        },
    });
    if let (Some(policy), Some(members)) = (policy, declaration.as_object_mut()) {
        members.insert(
            "UpdateReplacePolicy".to_string(),
            Value::String(policy.to_string()),
        );
    }
    json!({
        "Parameters": {
            NAME_PARAMETER: {"Type": "String"},
            DESCRIPTION_PARAMETER: {"Type": "String"},
            VALUE_PARAMETER: {"Type": "String"},
        },
        "Resources": {LOGICAL_ID: declaration},
        "Outputs": {HANDLE_OUTPUT: {"Value": {"Ref": LOGICAL_ID}}},
    })
    .to_string()
}

/// Poll `DescribeStacks` the way a client's waiter does and answer the `StackStatus` the stack
/// SETTLED on — the first status that is not an operation in flight — with the answer it was read
/// from.
async fn settled(case: &str, router: &MultiServiceRouter, stack: &str) -> (String, String) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let mut seen: Vec<String> = Vec::new();
    loop {
        let (code, body) =
            cloudformation(router, "DescribeStacks", &[member("StackName", stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStacks({stack}) must answer 200, got {code} {body}"
        );
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reported.is_empty() && !reported.ends_with(IN_FLIGHT_SUFFIX) {
            return (reported, body);
        }
        if seen.last().map(String::as_str) != Some(reported.as_str()) {
            seen.push(reported);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {stack} to settle, saw {seen:?}"
        );
        tokio::time::sleep(SETTLE_POLL).await;
    }
}

/// One stack event, reduced to the members this suite reads.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Event {
    event_id: String,
    logical_id: String,
    physical_id: String,
    status: String,
    reason: String,
}

/// Every event the stack has recorded, OLDEST FIRST, read across EVERY page.
///
/// `DescribeStackEvents` answers "events … with the most recently added events first" and is
/// `@paginated`, so the pages are followed through their `NextToken` and the whole stream is
/// reversed — exactly what a client's paginator hands its caller.
async fn stack_events(case: &str, router: &MultiServiceRouter, stack: &str) -> Vec<Event> {
    let mut events: Vec<Event> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut request = vec![member("StackName", stack)];
        if let Some(token) = &token {
            request.push(member("NextToken", token));
        }
        let (code, body) = cloudformation(router, "DescribeStackEvents", &request).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStackEvents({stack}) must answer 200, got {code} {body}"
        );
        events.extend(members_of(&body).into_iter().map(|event| Event {
            event_id: opt_element(event, "EventId").unwrap_or_default(),
            logical_id: opt_element(event, "LogicalResourceId").unwrap_or_default(),
            physical_id: opt_element(event, "PhysicalResourceId").unwrap_or_default(),
            status: opt_element(event, "ResourceStatus").unwrap_or_default(),
            reason: opt_element(event, "ResourceStatusReason").unwrap_or_default(),
        }));
        token = opt_element(&body, "NextToken").filter(|token| !token.is_empty());
        if token.is_none() {
            break;
        }
    }
    events.reverse();
    events
}

/// The handle the stack publishes for the secret right now: its `Ref` output.
fn published_handle(case: &str, described: &str) -> String {
    outputs_of(described)
        .get(HANDLE_OUTPUT)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no {HANDLE_OUTPUT} output in {described}"))
}

/// What Secrets Manager says about a secret when asked: the three states the model admits, which
/// is what "retained" and "not retained" are read as.
///
/// `DescribeSecret` either answers the secret — carrying a `DeletedDate` once its deletion has
/// been SCHEDULED, "the date the secret is scheduled for deletion" — or refuses with
/// `ResourceNotFoundException`, the one modelled refusal for a secret that service no longer holds
/// (`smithy_query(query="operation",operation="DescribeSecret")` models both the member and the
/// error). Only [`Self::Live`] is a secret a client can go on using, which is the state
/// `UpdateReplacePolicy: Retain` keeps one in; the other two are both the replacement having
/// taken it away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    /// Answered, with no `DeletedDate`: the secret is there and in service.
    Live,
    /// Answered, carrying a `DeletedDate`: its deletion is scheduled.
    DeletionScheduled,
    /// Refused `ResourceNotFoundException`: that service no longer holds it.
    Gone,
}

/// The modelled refusal of a read of a secret Secrets Manager does not hold, and the status its
/// model gives that error.
const SECRET_NOT_FOUND: &str = "ResourceNotFoundException";
const REFUSAL_STATUS: u16 = 400;

/// What Secrets Manager says about the secret `id` names, as the state above and the answer it was
/// read from.
///
/// A non-200 has to be exactly the modelled refusal: an answer of any other class says nothing
/// about whether the secret is held, so reading it as "gone" would pass this suite for the wrong
/// reason.
async fn held(router: &MultiServiceRouter, case: &str, id: &str) -> (Held, Value) {
    let (code, answered) = secretsmanager(router, "DescribeSecret", &json!({"SecretId": id})).await;
    if code != 200 {
        let refusal = answered["__type"]
            .as_str()
            .and_then(|raw| raw.split('#').next_back())
            .unwrap_or_default();
        assert_eq!(
            (code, refusal),
            (REFUSAL_STATUS, SECRET_NOT_FOUND),
            "case {case:?}: expected a read of {id:?} to be answered or refused \
             {SECRET_NOT_FOUND}, got {code} {answered}"
        );
        return (Held::Gone, answered);
    }
    let state = if answered["DeletedDate"].is_null() {
        Held::Live
    } else {
        Held::DeletionScheduled
    };
    (state, answered)
}

/// One row: the `UpdateReplacePolicy` the declaration carries, whether an in-place update runs
/// before the replacement, and whether the replaced secret must survive.
struct Row {
    case: &'static str,
    /// The segment the row's stack and secret names are built from, so no two rows collide.
    slug: &'static str,
    /// `None` is a declaration that states no `UpdateReplacePolicy` at all.
    policy: Option<&'static str>,
    /// Whether a revision that changes only properties the resource CAN take runs first.
    in_place_first: bool,
    /// Whether the replaced secret must outlive the update — true exactly for `Retain`.
    retains_the_old: bool,
}

/// The rows whose secret the attribute RETAINS: the replacement straight after the create, and
/// the one whose record an in-place update rewrote first.
fn retaining_rows() -> Vec<Row> {
    vec![
        Row {
            case: "a retained secret replaced straight after its create",
            slug: "retain-fresh",
            policy: Some(RETAIN),
            in_place_first: false,
            retains_the_old: true,
        },
        Row {
            case: "a retained secret replaced after an in-place update of its value",
            slug: "retain-after-in-place",
            policy: Some(RETAIN),
            in_place_first: true,
            retains_the_old: true,
        },
    ]
}

/// The rows whose secret the attribute does NOT retain: the value that states the deletion, and
/// the declaration that states no policy at all, whose documented default deletes it.
fn deleting_rows() -> Vec<Row> {
    vec![
        Row {
            case: "a secret whose declaration states Delete, replaced after an in-place update",
            slug: "delete-stated",
            policy: Some(DELETE),
            in_place_first: true,
            retains_the_old: false,
        },
        Row {
            case: "a secret replaced with no UpdateReplacePolicy declared at all",
            slug: "no-policy",
            policy: None,
            in_place_first: false,
            retains_the_old: false,
        },
    ]
}

/// RULE: see the module header. Drives one row end to end and asserts the whole of it.
async fn replacement_follows_the_rule(row: &Row) {
    let Row {
        case,
        slug,
        policy,
        in_place_first,
        retains_the_old,
    } = *row;
    let router = emulator();
    let stack = format!("secretreplacement{slug}");
    let first_name = format!("{slug}-first-secret");
    let second_name = format!("{slug}-second-secret");
    let body = template(policy);

    // The revision that CREATES the secret, under the first name.
    let mut creating = vec![member("StackName", &stack), member("TemplateBody", &body)];
    creating.extend(parameters(&first_name, "the first description", "first-value"));
    let (code, answer) = cloudformation(&router, "CreateStack", &creating).await;
    assert_eq!(
        code, 200,
        "case {case:?}: the create must be accepted, got {code} {answer}"
    );
    let stack_id = opt_element(&answer, "StackId")
        .unwrap_or_else(|| panic!("case {case:?}: no StackId in {answer}"));
    let (status, described_stack) = settled(case, &router, &stack).await;
    assert_eq!(
        status, CREATE_COMPLETE,
        "case {case:?}: expected the create to complete, got {status:?} {described_stack}"
    );
    let old_handle = published_handle(case, &described_stack);

    // What the OLD secret must still hold once the replacement has gone through: the material the
    // last revision that touched it in place left on it.
    let (mut expected_description, mut expected_value) =
        ("the first description", "first-value");
    if in_place_first {
        expected_description = "the second description";
        expected_value = "second-value";
        let mut in_place = vec![
            member("StackName", &stack),
            member("UsePreviousTemplate", "true"),
        ];
        in_place.extend(parameters(
            &first_name,
            expected_description,
            expected_value,
        ));
        let (code, answer) = cloudformation(&router, "UpdateStack", &in_place).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the in-place update must be accepted, got {code} {answer}"
        );
        let (status, described_stack) = settled(case, &router, &stack).await;
        assert_eq!(
            status, UPDATE_COMPLETE,
            "case {case:?}: expected the in-place update to complete, got {status:?} \
             {described_stack}"
        );
        // An update that changes nothing create-only is NOT a replacement: the resource keeps its
        // identity, so the handle the stack publishes is still the one it published before.
        let unchanged = published_handle(case, &described_stack);
        assert_eq!(
            unchanged, old_handle,
            "case {case:?}: expected the in-place update to keep the handle {old_handle:?}, got \
             {unchanged:?}"
        );
        // ...and no event of it announces a replacement.
        let claimed: Vec<Event> = stack_events(case, &router, &stack)
            .await
            .into_iter()
            .filter(|event| event.reason == REPLACEMENT_REASON)
            .collect();
        assert!(
            claimed.is_empty(),
            "case {case:?}: expected no replacement reason on an in-place update, got {claimed:?}"
        );
    }

    // The events of the REPLACING update are the ones this stack had not recorded yet.
    let before: BTreeSet<String> = stack_events(case, &router, &stack)
        .await
        .into_iter()
        .map(|event| event.event_id)
        .collect();

    // The replacement under test: only the create-only `Name` moves, so the secret that exists
    // cannot become the one declared and the stack creates a new one.
    let mut replacing = vec![
        member("StackName", &stack),
        member("UsePreviousTemplate", "true"),
    ];
    replacing.extend(parameters(
        &second_name,
        expected_description,
        expected_value,
    ));
    let (code, answer) = cloudformation(&router, "UpdateStack", &replacing).await;
    assert_eq!(
        code, 200,
        "case {case:?}: the replacement must be accepted, got {code} {answer}"
    );
    let (status, described_stack) = settled(case, &router, &stack).await;
    assert_eq!(
        status, UPDATE_COMPLETE,
        "case {case:?}: expected the replacement to complete, got {status:?} {described_stack}"
    );
    let new_handle = published_handle(case, &described_stack);
    assert_ne!(
        new_handle, old_handle,
        "case {case:?}: expected the replacement to publish a handle of its own, got \
         {new_handle:?}"
    );

    // The vocabulary of the replacement, in the order the stream records it.
    let recorded = stack_events(case, &router, &stack).await;
    let about_the_resource: Vec<&Event> = recorded
        .iter()
        .filter(|event| event.logical_id == LOGICAL_ID && !before.contains(&event.event_id))
        .collect();
    let announced = about_the_resource
        .iter()
        .position(|event| event.status == UPDATE_IN_PROGRESS && event.reason == REPLACEMENT_REASON)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected an {UPDATE_IN_PROGRESS} event reading \
                 {REPLACEMENT_REASON:?}, got {about_the_resource:?}"
            )
        });
    let completed = about_the_resource
        .iter()
        .position(|event| event.status == UPDATE_COMPLETE && event.physical_id == new_handle)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected an {UPDATE_COMPLETE} event naming {new_handle:?}, got \
                 {about_the_resource:?}"
            )
        });
    assert!(
        announced < completed,
        "case {case:?}: expected the replacement to be announced before it completed, got \
         {about_the_resource:?}"
    );
    // A replacement is not a first create, so none of its events is reported in that vocabulary.
    let as_a_create: Vec<&Event> = about_the_resource
        .iter()
        .copied()
        .filter(|event| event.status.starts_with(CREATE_FAMILY))
        .collect();
    assert!(
        as_a_create.is_empty(),
        "case {case:?}: expected no {CREATE_FAMILY}* event for a replacement, got {as_a_create:?}"
    );

    // ...and what the cleanup phase did with the resource it replaced.
    let cleanup: Vec<&Event> = about_the_resource
        .iter()
        .copied()
        .filter(|event| event.status.starts_with(DELETE_FAMILY))
        .collect();
    let first_cleanup = about_the_resource
        .iter()
        .position(|event| event.status.starts_with(DELETE_FAMILY))
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the replacement's cleanup to be reported, got \
                 {about_the_resource:?}"
            )
        });
    assert!(
        completed < first_cleanup,
        "case {case:?}: expected the cleanup of the old secret after the replacement completed, \
         got {about_the_resource:?}"
    );
    if retains_the_old {
        let skipped: Vec<(String, String)> = cleanup
            .iter()
            .map(|event| (event.status.clone(), event.physical_id.clone()))
            .collect();
        assert_eq!(
            skipped,
            vec![(DELETE_SKIPPED.to_string(), old_handle.clone())],
            "case {case:?}: expected the only delete-family event to be {DELETE_SKIPPED} naming \
             {old_handle:?}, got {skipped:?}"
        );
    } else {
        let concluded = cleanup
            .last()
            .unwrap_or_else(|| panic!("case {case:?}: expected a cleanup event, got {cleanup:?}"));
        assert_eq!(
            (concluded.status.as_str(), concluded.physical_id.as_str()),
            (DELETE_COMPLETE, old_handle.as_str()),
            "case {case:?}: expected the cleanup of {old_handle:?} to conclude {DELETE_COMPLETE}, \
             got {cleanup:?}"
        );
        let skipped: Vec<&Event> = cleanup
            .iter()
            .copied()
            .filter(|event| event.status == DELETE_SKIPPED)
            .collect();
        assert!(
            skipped.is_empty(),
            "case {case:?}: expected no {DELETE_SKIPPED} where the policy deletes the old secret, \
             got {skipped:?}"
        );
    }

    // The replacement itself is a secret of the owning service, holding what the revision declared.
    let (code, read) = secretsmanager(
        &router,
        "GetSecretValue",
        &json!({"SecretId": new_handle}),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected the replacement {new_handle:?} to be served, got {code} {read}"
    );
    assert_eq!(
        (
            read["Name"].as_str(),
            read["SecretString"].as_str(),
        ),
        (Some(second_name.as_str()), Some(expected_value)),
        "case {case:?}: expected the replacement to hold the declared name and value, got {read}"
    );

    // ...and the secret it replaced is exactly where its own attribute leaves it.
    let (state, old) = held(&router, case, &first_name).await;
    if !retains_the_old {
        assert_ne!(
            state,
            Held::Live,
            "case {case:?}: expected the replaced secret {first_name:?} to be taken away by the \
             replacement, got {state:?} from {old}"
        );
        return;
    }
    assert_eq!(
        state,
        Held::Live,
        "case {case:?}: expected the retained secret {first_name:?} to still be in service, got \
         {state:?} from {old}"
    );
    assert_eq!(
        old["ARN"].as_str(),
        Some(old_handle.as_str()),
        "case {case:?}: expected the retained secret to still be the one the stack published, got \
         {old}"
    );
    assert_eq!(
        old["Description"].as_str(),
        Some(expected_description),
        "case {case:?}: expected the retained secret to keep its description, got {old}"
    );
    let (code, value) = secretsmanager(
        &router,
        "GetSecretValue",
        &json!({"SecretId": first_name}),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected the retained secret's value to still be served, got {code} \
         {value}"
    );
    assert_eq!(
        value["SecretString"].as_str(),
        Some(expected_value),
        "case {case:?}: expected the retained secret to keep its material, got {value}"
    );
    let stages: Vec<&str> = value["VersionStages"]
        .as_array()
        .map(|stages| stages.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    assert!(
        stages.contains(&CURRENT_STAGE),
        "case {case:?}: expected the retained version to still be {CURRENT_STAGE}, got {stages:?}"
    );

    // A resource `Retain` kept is one the stack has RELEASED, so deleting the stack takes down
    // only the replacement.
    let (code, answer) = cloudformation(
        &router,
        "DeleteStack",
        &[member("StackName", &stack)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: the stack's deletion must be accepted, got {code} {answer}"
    );
    // A deleted stack is addressed by its id: CloudFormation answers nothing for the NAME of a
    // stack it no longer holds.
    let (status, described_stack) = settled(case, &router, &stack_id).await;
    assert_eq!(
        status, DELETE_COMPLETE,
        "case {case:?}: expected the stack's deletion to complete, got {status:?} \
         {described_stack}"
    );
    let (state, survivor) = held(&router, case, &first_name).await;
    assert_eq!(
        state,
        Held::Live,
        "case {case:?}: expected the retained secret to outlive the stack, got {state:?} from \
         {survivor}"
    );
    let (state, removed) = held(&router, case, &new_handle).await;
    assert_ne!(
        state,
        Held::Live,
        "case {case:?}: expected the replacement to be deleted with its stack, got {state:?} from \
         {removed}"
    );
}

/// RULE: a replacement reports the UPDATE vocabulary, and `UpdateReplacePolicy: Retain` keeps the
/// secret it replaced — material, staging label and all — through the update and the stack's own
/// deletion.
#[tokio::test]
async fn a_retained_secret_outlives_the_replacement_that_renamed_it() {
    for row in retaining_rows() {
        replacement_follows_the_rule(&row).await;
    }
}

/// RULE, the other disposition: the same UPDATE vocabulary, and a declaration that does not retain
/// the old secret has it deleted by its owning service, with the event stream saying so.
#[tokio::test]
async fn a_replacement_deletes_the_old_secret_unless_the_policy_retains_it() {
    for row in deleting_rows() {
        replacement_follows_the_rule(&row).await;
    }
}
