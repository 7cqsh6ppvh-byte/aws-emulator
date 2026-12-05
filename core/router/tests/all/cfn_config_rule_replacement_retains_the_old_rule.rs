// SPDX-License-Identifier: CC0-1.0

//! How a CloudFormation stack UPDATE that has to REPLACE an `AWS::Config::ConfigRule` narrates
//! the replacement, and what becomes of the rule it replaced.
//!
//! RULE: an update that restates a property the owning service's own update API cannot take
//! REPLACES the resource, and CloudFormation narrates that on the LOGICAL resource as the
//! UPDATE's own events — `UPDATE_IN_PROGRESS` carrying "Requested update requires the creation
//! of a new physical resource; hence creating one.", then `UPDATE_IN_PROGRESS` "Resource
//! creation Initiated" and `UPDATE_COMPLETE` on the NEW physical id — never as a first create;
//! and what becomes of the OLD physical resource in the update's cleanup phase is that
//! declaration's `UpdateReplacePolicy`, which `Retain` keeps (one `DELETE_SKIPPED` naming the
//! old id, nothing asked of the owning service, the resource left where it was) while every
//! other value deletes it.
//!
//! Here the resource is a Config rule, whose `ConfigRuleName` is the one property
//! `PutConfigRule` cannot move — "Adds or updates an Config rule" takes the rule BY that name,
//! so a declaration stating another name asks for a rule the one that exists cannot become —
//! while every other property of the type IS a member of that call and so is applied in place.
//!
//! Why it matters: a client watching `DescribeStackEvents` to learn whether an update replaced
//! a resource cannot tell a replacement from a first create when the events say `CREATE_*`, and
//! loses the documented reason that says a replacement happened at all; and a rule declared
//! `UpdateReplacePolicy: Retain` — whose whole point is to outlive the stack's reference to it,
//! with the evaluation history it holds — being deleted destroys that history irrecoverably.
//!
//! The rows differ along what the rule generalises over: the `UpdateReplacePolicy` the rule's
//! declaration carries (`Retain`, none at all, `Delete`, `Snapshot`) and whether an IN-PLACE
//! revision was applied to the rule first — so the narration is asserted over every value the
//! attribute takes and over a resource the stack has already updated once.
//!
//! Two crates have to agree for this to hold — CloudFormation plans the replacement and its
//! cleanup, AWS Config holds both rules and the configuration recorder a rule needs — so the
//! suite lives here rather than in either one.
//!
//! Every wait here looks again until the condition it needs holds, on a generous deadline;
//! nothing is asserted about elapsed time.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{elements, form_encode, members_of, opt_element, physical_ids_of};

/// The Region every request here is signed for, and so the Region the stack belongs to.
const REGION: &str = "us-west-2";

/// The account id every ARN this emulator mints carries, which the recorder's declared role
/// ARN is written under.
const ACCOUNT_ID: &str = "000000000000";

/// Config's `X-Amz-Target` prefix, from its model's service shape (`StarlingDoveService`), and
/// the signing name its credential scope carries (`sigv4Name: config`).
const CONFIG_TARGET_PREFIX: &str = "StarlingDoveService";
/// See [`CONFIG_TARGET_PREFIX`].
const CONFIG_SIGNING_NAME: &str = "config";

/// The logical ids every row declares its two resources under.
const RULE_LOGICAL_ID: &str = "Rule";
/// See [`RULE_LOGICAL_ID`].
const RECORDER_LOGICAL_ID: &str = "Recorder";

/// The template type of the replaced resource.
const CONFIG_RULE_TYPE: &str = "AWS::Config::ConfigRule";

/// The statuses a row reads off its stack's operations — `UPDATE_COMPLETE` and
/// `DELETE_COMPLETE` being the RESOURCE statuses of the same names as well, which a stack and
/// one of its resources report the same word for.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// The further resource statuses a replacement's narration is asserted over.
const UPDATE_IN_PROGRESS: &str = "UPDATE_IN_PROGRESS";
const DELETE_IN_PROGRESS: &str = "DELETE_IN_PROGRESS";
const DELETE_SKIPPED: &str = "DELETE_SKIPPED";

/// The fixed `ResourceStatusReason` CloudFormation writes on the event that OPENS the creation
/// of a resource an update replaces, and the one it writes once that create has gone to the
/// service that owns the resource.
const REPLACEMENT_OPENS: &str =
    "Requested update requires the creation of a new physical resource; hence creating one.";
const CREATION_INITIATED: &str = "Resource creation Initiated";

/// The error code Config answers for a rule it does not hold (`NoSuchConfigRuleException`, the
/// 400 `DescribeConfigRules` models).
const NO_SUCH_RULE: &str = "NoSuchConfigRuleException";

/// The `ConfigRuleState` Config reports a rule it holds in.
const RULE_ACTIVE: &str = "ACTIVE";

/// How long a stack operation is given to reach a terminal status, and a rule to read as the
/// row expects. Well above the spans this emulator's own clock-owed transitions take.
const PATIENCE: Duration = Duration::from_secs(60);

/// How often the stack is looked at again while waiting.
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// The rule's `Description` in each revision: a member `PutConfigRule` takes, so it is applied
/// in place — restated beside the create-only name, so each row also proves the rule in force
/// carries the revision's whole declaration.
const DESCRIPTION_BEFORE: &str = "buckets must have versioning on";
const DESCRIPTION_IN_PLACE: &str = "buckets must have versioning on (reworded in place)";
const DESCRIPTION_AFTER: &str = "buckets must have versioning on (restated by the replacement)";

/// The managed rule every row's declaration is an instance of: "If you are adding an Config
/// managed rule, you must specify the rule's identifier for the SourceIdentifier key".
const MANAGED_RULE: &str = "S3_BUCKET_VERSIONING_ENABLED";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
///
/// One router per ROW, so each row's Config holds only its own records: "one customer managed
/// configuration recorder per account per Region" is a quota of that service's, and a rule can
/// only be written while the account has such a recorder.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_configservice_starlingdoveservice::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in [`REGION`], which
/// is what routes the request and what each handler reads its Region from. The signature is
/// never checked: this router runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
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
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one Config operation over its awsJson1_1 wire.
async fn config(router: &MultiServiceRouter, operation: &str, request: &Value) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header(
            "host",
            format!("{CONFIG_SIGNING_NAME}.{REGION}.amazonaws.com"),
        )
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("{CONFIG_TARGET_PREFIX}.{operation}"),
        )
        .header("authorization", authorization(CONFIG_SIGNING_NAME))
        .body(Bytes::from(
            serde_json::to_vec(request).expect("the request serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// The wire error code of a Config refusal: awsJson1_1 carries it as the body's `__type`.
fn config_error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', '/'])
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// What Config answers when asked for the one rule named `name`: the HTTP status, and the rule
/// itself where it holds one.
async fn described_rule(router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    let (status, body) = config(
        router,
        "DescribeConfigRules",
        &json!({ "ConfigRuleNames": [name] }),
    )
    .await;
    let rule = body
        .get("ConfigRules")
        .and_then(Value::as_array)
        .and_then(|rules| rules.first())
        .cloned();
    match rule {
        Some(rule) => (status, rule),
        None => (status, body),
    }
}

/// The rule Config reports under `name` once it holds it, looked for again until it does: a
/// stack's deployment is driven by the operation that started it, so the row waits for the
/// condition rather than for a span.
async fn held_rule(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let (status, described) = described_rule(router, name).await;
        if status == 200 || Instant::now() >= deadline {
            assert_eq!(
                status, 200,
                "case {case:?}: expected Config to hold the rule {name:?}, DescribeConfigRules \
                 answered {status} {described}"
            );
            assert_eq!(
                described["ConfigRuleName"].as_str(),
                Some(name),
                "case {case:?}: expected the rule Config reports to be {name:?}, got {described}"
            );
            assert_eq!(
                described["ConfigRuleState"].as_str(),
                Some(RULE_ACTIVE),
                "case {case:?}: expected Config to report {name:?} {RULE_ACTIVE}, got {described}"
            );
            return described;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One row: the `UpdateReplacePolicy` the rule's declaration carries, whether an in-place
/// revision is applied before the replacing one, and what the stack must report — and Config
/// must hold — for the rule the replacement superseded.
struct Row {
    case: &'static str,
    /// The prefix every name this row declares carries, so a row's names say which row made
    /// them.
    prefix: &'static str,
    /// `None` is a declaration that states no `UpdateReplacePolicy` at all, which is the
    /// documented default: the old physical resource is deleted.
    policy: Option<&'static str>,
    /// Whether an IN-PLACE revision of the rule is applied before the replacing one, so the
    /// replacement is narrated for a resource the stack has already updated once.
    in_place_first: bool,
    /// The `DELETE_*` events the logical resource must report for the replacement, in order.
    teardown: &'static [&'static str],
    /// Whether Config must still hold the rule the update replaced.
    retained: bool,
}

impl Row {
    fn stack(&self) -> String {
        format!("{}-stack", self.prefix)
    }

    /// The rule's name before the replacing revision — the resource's physical id, since "Ref
    /// returns the rule name".
    fn rule_before(&self) -> String {
        format!("{}-rule-a", self.prefix)
    }

    /// ...and the one the replacing revision asks for, which is a value the rule that exists
    /// cannot take.
    fn rule_after(&self) -> String {
        format!("{}-rule-b", self.prefix)
    }

    /// The configuration recorder the rule needs: "A rule evaluates the configuration changes a
    /// customer managed recorder captures", so there has to be one for `PutConfigRule` to be
    /// served at all. Unchanged by every revision below.
    fn recorder(&self) -> Value {
        json!({
            "Type": "AWS::Config::ConfigurationRecorder",
            "Properties": {
                "Name": format!("{}-recorder", self.prefix),
                "RoleARN": format!("arn:aws:iam::{ACCOUNT_ID}:role/{}-config", self.prefix),
                "RecordingGroup": { "AllSupported": true, "IncludeGlobalResourceTypes": false },
            },
        })
    }

    /// The rule's declaration, with the resource attribute the row states.
    fn rule_declaration(&self, name: &str, description: &str) -> Value {
        let mut declaration = json!({
            "Type": CONFIG_RULE_TYPE,
            "DependsOn": [RECORDER_LOGICAL_ID],
            "Properties": {
                "ConfigRuleName": name,
                "Description": description,
                "Source": { "Owner": "AWS", "SourceIdentifier": MANAGED_RULE },
                "Scope": { "ComplianceResourceTypes": ["AWS::S3::Bucket"] },
            },
        });
        if let Some(policy) = self.policy {
            declaration
                .as_object_mut()
                .expect("the declaration is an object")
                .insert("UpdateReplacePolicy".to_string(), json!(policy));
        }
        declaration
    }

    /// One revision's template: the recorder, and the rule under `name` with `description`.
    fn template(&self, name: &str, description: &str) -> String {
        json!({
            "Resources": {
                RECORDER_LOGICAL_ID: self.recorder(),
                RULE_LOGICAL_ID: self.rule_declaration(name, description),
            },
        })
        .to_string()
    }

    fn template_before(&self) -> String {
        self.template(&self.rule_before(), DESCRIPTION_BEFORE)
    }

    /// The revision the row applies IN PLACE first: another `Description`, which is a member
    /// `PutConfigRule` takes, so the rule keeps its name and its identity.
    fn template_in_place(&self) -> String {
        self.template(&self.rule_before(), DESCRIPTION_IN_PLACE)
    }

    fn template_after(&self) -> String {
        self.template(&self.rule_after(), DESCRIPTION_AFTER)
    }

    /// The `Description` in force for the rule the replacement superseded, which a retained one
    /// must still carry.
    fn description_in_force(&self) -> &'static str {
        if self.in_place_first {
            DESCRIPTION_IN_PLACE
        } else {
            DESCRIPTION_BEFORE
        }
    }
}

/// The `DELETE_*` events a replacement reports for the old physical resource: one skipped
/// record under `Retain`, and the delete pair under every other value.
const RETAINED: &[&str] = &[DELETE_SKIPPED];
const DELETED: &[&str] = &[DELETE_IN_PROGRESS, DELETE_COMPLETE];

/// The rows: every value `UpdateReplacePolicy` takes and a declaration stating none, over a rule
/// the stack had already updated in place and one it had not.
const ROWS: &[Row] = &[
    Row {
        case: "a rule renamed under UpdateReplacePolicy Retain",
        prefix: "cfg-repl-retain",
        policy: Some("Retain"),
        in_place_first: false,
        teardown: RETAINED,
        retained: true,
    },
    Row {
        case: "a rule reworded in place and then renamed under UpdateReplacePolicy Retain",
        prefix: "cfg-repl-twice",
        policy: Some("Retain"),
        in_place_first: true,
        teardown: RETAINED,
        retained: true,
    },
    Row {
        case: "a rule renamed with no UpdateReplacePolicy declared",
        prefix: "cfg-repl-default",
        policy: None,
        in_place_first: false,
        teardown: DELETED,
        retained: false,
    },
    Row {
        case: "a rule renamed under UpdateReplacePolicy Delete",
        prefix: "cfg-repl-delete",
        policy: Some("Delete"),
        in_place_first: true,
        teardown: DELETED,
        retained: false,
    },
    Row {
        // "For resources that support snapshots, CloudFormation creates a snapshot for the
        // resource before deleting it" — AWS Config takes no snapshot of a rule, so there is
        // none to take and the rule the update superseded is deleted.
        case: "a rule renamed under UpdateReplacePolicy Snapshot, a type its service takes no \
               snapshot of",
        prefix: "cfg-repl-snapshot",
        policy: Some("Snapshot"),
        in_place_first: false,
        teardown: DELETED,
        retained: false,
    },
];

/// One event as this suite reads it: which event it is, the resource it reports, the status it
/// reports, the reason it carries and the physical id it names.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Reported {
    event_id: String,
    logical_id: String,
    status: String,
    reason: String,
    physical_id: String,
}

/// Every event `DescribeStackEvents` reports for one stack, oldest first — the operation
/// answers "the most recent events first", so the list is reversed into the order the stack
/// made them. Each member is read INSIDE its own block, so no event takes another's value.
///
/// Bounded by the pages a row's stack can have: a page carries a token only while there are
/// more events.
async fn reported_events(router: &MultiServiceRouter, case: &str, stack: &str) -> Vec<Reported> {
    const PAGE_BUDGET: usize = 32;
    let mut events: Vec<Reported> = Vec::new();
    let mut token = String::new();
    for _ in 0..PAGE_BUDGET {
        let mut members: Vec<(&str, &str)> = vec![("StackName", stack)];
        if !token.is_empty() {
            members.push(("NextToken", token.as_str()));
        }
        let (status, page) = cloudformation(router, "DescribeStackEvents", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStackEvents answered {status} {page}"
        );
        let member =
            |event: &str, name: &str| elements(event, name).first().cloned().unwrap_or_default();
        events.extend(members_of(&page).into_iter().map(|event| Reported {
            event_id: member(event, "EventId"),
            logical_id: member(event, "LogicalResourceId"),
            status: member(event, "ResourceStatus"),
            reason: member(event, "ResourceStatusReason"),
            physical_id: member(event, "PhysicalResourceId"),
        }));
        match opt_element(&page, "NextToken") {
            Some(next) if !next.is_empty() => token = next,
            _ => {
                events.reverse();
                return events;
            }
        }
    }
    panic!("case {case:?}: the stack's events did not end within {PAGE_BUDGET} pages")
}

/// The stack as it reads once its operation has reached a TERMINAL status, polled rather than
/// slept for: how many spans a deployment takes is the deployment's to decide. `stack` is the
/// name while the stack is there and its id once it is deleted, which is what a deleted stack
/// is still reported under.
///
/// A stack still in flight when the deadline passes is reported AS that — a deployment that
/// never settles is a different failure from one that settled on another status, and saying so
/// here is what makes the two tellable apart from the failure text.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let (status, described) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStacks answered {status} {described}"
        );
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stack {stack:?} did not leave {reported:?} within {PATIENCE:?}, \
             read as {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The status the stack settled on, asserted to be `wanted`, and the body it was read from.
async fn settled_on(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    wanted: &str,
) -> (String, String) {
    let described = settled_stack(router, case, stack).await;
    let reported = opt_element(&described, "StackStatus").unwrap_or_default();
    assert_eq!(
        reported, wanted,
        "case {case:?}: expected the stack {wanted}, got {reported:?} in {described}"
    );
    (reported, described)
}

/// The physical resource id the stack reports for the rule right now, which is the rule's name
/// — "Ref returns the rule name".
async fn rule_id_of(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let (status, resources) =
        cloudformation(router, "DescribeStackResources", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeStackResources answered {status} {resources}"
    );
    physical_ids_of(&resources)
        .get(RULE_LOGICAL_ID)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no {RULE_LOGICAL_ID} resource in {resources}"))
}

/// Apply `template` to `stack` and assert the update reaches `UPDATE_COMPLETE`.
async fn update(router: &MultiServiceRouter, case: &str, stack: &str, template: &str) {
    let (status, answered) = cloudformation(
        router,
        "UpdateStack",
        &[("StackName", stack), ("TemplateBody", template)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateStack answered {status} {answered}"
    );
    settled_on(router, case, stack, UPDATE_COMPLETE).await;
}

/// RULE, every row: the stack is created with the rule its declaration names; the revision that
/// restates the rule's `ConfigRuleName` reaches `UPDATE_COMPLETE`; the logical resource's new
/// events are the UPDATE's own — the opening one carrying CloudFormation's fixed replacement
/// reason, then "Resource creation Initiated" and `UPDATE_COMPLETE` on the NEW physical id, with
/// no `CREATE_*` event among them — and its `DELETE_*` events are exactly what the declaration's
/// `UpdateReplacePolicy` asks for, naming the OLD physical id; the new rule really exists in AWS
/// Config carrying the revision's declaration, and the rule it replaced is still held there
/// under `Retain` — with the identity and the configuration it had — and gone under every other
/// value, the stack's own deletion leaving a retained one exactly where it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replaced_config_rule_is_narrated_as_an_update_and_kept_by_its_update_replace_policy() {
    for row in ROWS {
        let case = row.case;
        let stack = row.stack();
        // One router — one engine, one account's Config — per row, so no row's recorder or rule
        // is another's.
        let router = build_router();

        let (status, created) = cloudformation(
            &router,
            "CreateStack",
            &[
                ("StackName", &stack),
                ("TemplateBody", &row.template_before()),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStack answered {status} {created}"
        );
        // A DELETED stack is no longer reported under its NAME, so the read that waits out the
        // deletion below addresses it by the id the create minted.
        let stack_id = opt_element(&created, "StackId").unwrap_or_default();
        assert!(
            !stack_id.is_empty(),
            "case {case:?}: expected CreateStack to report a StackId, got {created}"
        );
        settled_on(&router, case, &stack, CREATE_COMPLETE).await;

        let before = rule_id_of(&router, case, &stack).await;
        assert_eq!(
            before,
            row.rule_before(),
            "case {case:?}: a declaration that states the rule's name is the name the rule has"
        );
        let created_rule = held_rule(&router, case, &before).await;
        assert_eq!(
            created_rule["Description"].as_str(),
            Some(DESCRIPTION_BEFORE),
            "case {case:?}: expected the created rule to carry the declared Description, got \
             {created_rule}"
        );
        // The identity AWS Config minted for it, which a resource the stack UPDATES keeps and a
        // resource it REPLACES cannot have.
        let identity_before = created_rule["ConfigRuleId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            !identity_before.is_empty(),
            "case {case:?}: expected Config to report a ConfigRuleId for {before:?}, got \
             {created_rule}"
        );

        // The IN-PLACE revision, where the row applies one: a change `PutConfigRule` takes,
        // which the rule that exists takes while keeping its name and the id Config minted.
        if row.in_place_first {
            update(&router, case, &stack, &row.template_in_place()).await;
            let in_place_id = rule_id_of(&router, case, &stack).await;
            assert_eq!(
                in_place_id, before,
                "case {case:?}: an in-place update keeps the physical resource id, expected \
                 {before:?}"
            );
            let in_place = held_rule(&router, case, &before).await;
            assert_eq!(
                in_place["Description"].as_str(),
                Some(DESCRIPTION_IN_PLACE),
                "case {case:?}: expected the in-place update to reach the rule {before:?}, got \
                 {in_place}"
            );
            assert_eq!(
                in_place["ConfigRuleId"].as_str(),
                Some(identity_before.as_str()),
                "case {case:?}: an in-place update leaves the rule's own id alone, got {in_place}"
            );
        }

        // The events the earlier operations made, so what the replacing update adds is read
        // apart from them.
        let seen: BTreeSet<String> = reported_events(&router, case, &stack)
            .await
            .into_iter()
            .map(|event| event.event_id)
            .collect();

        update(&router, case, &stack, &row.template_after()).await;

        // What the logical resource's new events say, in the order the stack made them, and the
        // identity the stack publishes for it now.
        let after = rule_id_of(&router, case, &stack).await;
        assert_eq!(
            after,
            row.rule_after(),
            "case {case:?}: expected the stack to publish the replacement's own name"
        );
        let fresh: Vec<Reported> = reported_events(&router, case, &stack)
            .await
            .into_iter()
            .filter(|event| !seen.contains(&event.event_id) && event.logical_id == RULE_LOGICAL_ID)
            .collect();
        let narration: Vec<(String, String, String)> = fresh
            .iter()
            .map(|event| {
                (
                    event.status.clone(),
                    event.reason.clone(),
                    event.physical_id.clone(),
                )
            })
            .collect();

        assert!(
            fresh.iter().all(|event| !event.status.starts_with("CREATE_")),
            "case {case:?}: a replacement is narrated on the logical resource as the update's \
             own events, expected no CREATE_* among them, got {narration:?}"
        );
        assert_eq!(
            fresh
                .iter()
                .filter(|event| event.status == UPDATE_IN_PROGRESS
                    && event.reason == REPLACEMENT_OPENS)
                .count(),
            1,
            "case {case:?}: expected one {UPDATE_IN_PROGRESS} carrying {REPLACEMENT_OPENS:?}, \
             got {narration:?}"
        );
        assert!(
            fresh.iter().any(|event| event.status == UPDATE_IN_PROGRESS
                && event.reason == CREATION_INITIATED
                && event.physical_id == after),
            "case {case:?}: expected {UPDATE_IN_PROGRESS} {CREATION_INITIATED:?} on the new \
             physical id {after:?}, got {narration:?}"
        );
        assert!(
            fresh
                .iter()
                .any(|event| event.status == UPDATE_COMPLETE && event.physical_id == after),
            "case {case:?}: expected {UPDATE_COMPLETE} on the new physical id {after:?}, got \
             {narration:?}"
        );
        // The replacement is narrated BEFORE its old half is dealt with: the cleanup of what an
        // update replaced follows the change going through — and each of those events names the
        // OLD physical resource, which is the resource the policy is about.
        let teardown: Vec<(String, String)> = fresh
            .iter()
            .filter(|event| event.status.starts_with("DELETE_"))
            .map(|event| (event.status.clone(), event.physical_id.clone()))
            .collect();
        let wanted_teardown: Vec<(String, String)> = row
            .teardown
            .iter()
            .map(|status| ((*status).to_string(), before.clone()))
            .collect();
        assert_eq!(
            teardown, wanted_teardown,
            "case {case:?}: expected the replacement's DELETE_* events {wanted_teardown:?}, got \
             {narration:?}"
        );

        // The replacement really exists in AWS Config, carrying the revision's whole
        // declaration — and under an identity of its own, since it is another rule.
        let replacement = held_rule(&router, case, &after).await;
        assert_eq!(
            replacement["Description"].as_str(),
            Some(DESCRIPTION_AFTER),
            "case {case:?}: expected the rule in force to carry the revision's Description, got \
             {replacement}"
        );
        assert_ne!(
            replacement["ConfigRuleId"].as_str(),
            Some(identity_before.as_str()),
            "case {case:?}: a replacement is another rule, expected an id other than \
             {identity_before:?}"
        );

        // ...and what became of the rule the update replaced, which is its
        // `UpdateReplacePolicy`: `Retain` "keeps the resource without deleting" it, so Config
        // still holds it, under the id it was created with and the configuration that was in
        // force for it.
        let (status, old) = described_rule(&router, &before).await;
        if row.retained {
            let kept = held_rule(&router, case, &before).await;
            assert_eq!(
                kept["Description"].as_str(),
                Some(row.description_in_force()),
                "case {case:?}: expected the retained rule to keep the declaration in force for \
                 it before the replacement, got {kept}"
            );
            assert_eq!(
                kept["ConfigRuleId"].as_str(),
                Some(identity_before.as_str()),
                "case {case:?}: expected the retained rule to keep its own id, got {kept}"
            );
        } else {
            assert_eq!(
                (status, config_error_code(&old).as_str()),
                (400, NO_SUCH_RULE),
                "case {case:?}: expected the replaced rule {before:?} to be gone, \
                 DescribeConfigRules answered {status} {old}"
            );
        }

        // And a retained rule outlives the stack as well: the stack released it, so its own
        // deletion owes no call about it, while the replacement it manages is deleted.
        let (status, deleted) =
            cloudformation(&router, "DeleteStack", &[("StackName", &stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteStack answered {status} {deleted}"
        );
        settled_on(&router, case, &stack_id, DELETE_COMPLETE).await;
        let (status, gone) = described_rule(&router, &after).await;
        assert_eq!(
            (status, config_error_code(&gone).as_str()),
            (400, NO_SUCH_RULE),
            "case {case:?}: expected the stack's own deletion to delete {after:?}, \
             DescribeConfigRules answered {status} {gone}"
        );
        let (status, left) = described_rule(&router, &before).await;
        if row.retained {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the retained rule {before:?} to outlive the stack, \
                 DescribeConfigRules answered {status} {left}"
            );
            assert_eq!(
                left["ConfigRuleId"].as_str(),
                Some(identity_before.as_str()),
                "case {case:?}: expected the retained rule to be exactly the one the create \
                 made, got {left}"
            );
        } else {
            assert_eq!(
                (status, config_error_code(&left).as_str()),
                (400, NO_SUCH_RULE),
                "case {case:?}: expected {before:?} to have been gone before the stack's \
                 deletion, DescribeConfigRules answered {status} {left}"
            );
        }
    }
}
