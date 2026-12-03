// SPDX-License-Identifier: CC0-1.0

//! Replacing an `AWS::Glue::Database` whose declared name an update changes, under each value
//! `UpdateReplacePolicy` takes.
//!
//! RULE under test: **an update that asks a resource for a value one of its create-only
//! properties cannot take REPLACES that resource INSIDE the update, so every event the stack
//! records for that logical id belongs to the UPDATE family — `UPDATE_IN_PROGRESS` announcing
//! that a new physical resource is being created, `UPDATE_IN_PROGRESS` reporting that create
//! initiated, then `UPDATE_COMPLETE` carrying the NEW physical id — and what becomes of the OLD
//! physical resource in the update's cleanup phase is that resource's own
//! `UpdateReplacePolicy`: `Retain` asks the owning service NOTHING about it and records one
//! `DELETE_SKIPPED` against the old physical id, so the resource and everything inside it
//! outlive both the update and the stack's own deletion, while every other value deletes it and
//! records `DELETE_IN_PROGRESS` then `DELETE_COMPLETE` against it.**
//!
//! A Data Catalog database is the case that shows what a skipped delete is WORTH: the tables a
//! client created inside the database are not the stack's resources at all, and "after
//! completing this operation, you no longer have access to the tables (and all table versions
//! and partitions that might belong to the tables) … in the deleted database"
//! (`DeleteDatabase`), so a replacement that deletes a database declared `Retain` destroys
//! metadata no stack ever recorded. The database's name lives inside the `DatabaseInput`
//! structure `CreateDatabase` takes, which AWS Glue identifies the database by and publishes no
//! call to change, so a declaration stating another name asks for a database the one that
//! exists cannot become.
//!
//! Two crates have to agree for that to hold — CloudFormation decides whether the resource is
//! replaced, how the replacement is reported and whether a delete is issued at all, and AWS
//! Glue is the service that holds the catalog and answers `GetDatabase` and `GetTables` for it
//! — so the suite lives here rather than in either of them.
//!
//! The rows differ along what the rule generalises over rather than restating one template: the
//! `UpdateReplacePolicy` the declaration carries (each of the three values the attribute
//! publishes and a declaration stating none, whose documented default is to delete), and
//! whether the replacing update follows an IN-PLACE update of the same database, so the
//! attribute and the identity are read off a record an earlier update already rewrote rather
//! than off a freshly created one. That in-place revision is the other side of the same rule: a
//! declaration restating only what `UpdateDatabase` takes is applied to the database that
//! exists, keeps its physical id and carries no replacement sentence.
//!
//! Every assertion is a client's: the stack is read through `DescribeStacks`,
//! `DescribeStackResource` and `DescribeStackEvents` — the events of one operation picked out by
//! the `ClientRequestToken` that operation was called with — and both databases through AWS
//! Glue's own wire, so a database reported as retained is one that service really still holds.
//!
//! Nothing is waited out: the stack's own due instants are pulled into the past
//! ([`crate::cloudformation_stack_clock`]) and a read then settles the store, so each case
//! drives the emulator's clock instead of racing the host's.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_stack_clock::settle_the_stacks;
use crate::query_wire::{form_encode, members_of, opt_element};

/// The Region every call here is signed for and addressed in, and so the Region the catalog
/// databases live in.
const REGION: &str = "us-west-2";

/// The CloudFormation API version an awsQuery body carries.
const CLOUDFORMATION_VERSION: &str = "2010-05-15";

/// The logical id the database is declared under, and the template parameter its name reads —
/// the parameter is what makes a rename a change of the stack's INPUT rather than of its
/// template, which is how a client renames a resource in practice.
const LOGICAL_ID: &str = "Database";
const PARAMETER: &str = "DatabaseNameParam";

/// The table a CLIENT creates inside the database the stack made — not a resource of the stack,
/// which is what makes it the metadata a skipped delete preserves.
const PROBE_TABLE: &str = "probe";

/// The three values `UpdateReplacePolicy` publishes: `Delete` ("CloudFormation deletes the
/// resource"), `Retain` ("CloudFormation keeps the resource without deleting the resource or its
/// contents") and `Snapshot` ("for resources that support snapshots, CloudFormation creates a
/// snapshot for the resource before deleting it"). Written out rather than read off a crate
/// constant: these are the words a template author writes, so a literal is what catches the
/// attribute being read under another spelling.
const RETAIN: &str = "Retain";
const DELETE: &str = "Delete";
const SNAPSHOT: &str = "Snapshot";

/// The statuses a client reads off the wire, spelled out for the reason [`RETAIN`] is.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_IN_PROGRESS: &str = "UPDATE_IN_PROGRESS";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const DELETE_IN_PROGRESS: &str = "DELETE_IN_PROGRESS";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";
const DELETE_SKIPPED: &str = "DELETE_SKIPPED";
const DELETE_FAILED: &str = "DELETE_FAILED";

/// The sentence CloudFormation records on the `UPDATE_IN_PROGRESS` event that OPENS the creation
/// of a resource an update replaces — entirely fixed text, which is what distinguishes a
/// replacement from a change applied to the resource that was already there.
const REPLACEMENT_REASON: &str =
    "Requested update requires the creation of a new physical resource; hence creating one.";

/// The sentence CloudFormation records on the in-progress event that reports the create of the
/// replacement reached the resource's provisioner — fixed text too.
const CREATION_INITIATED: &str = "Resource creation Initiated";

/// Any status of an operation still in flight, as `StackStatus` spells them.
const IN_FLIGHT_SUFFIX: &str = "_IN_PROGRESS";

/// The two families of resource status, as a client branches on their prefixes.
const CREATE_FAMILY: &str = "CREATE_";
const UPDATE_FAMILY: &str = "UPDATE_";

/// The refusal AWS Glue answers a read of a database it does not hold with, and the sentence it
/// words that refusal in — the one variable part being the database the request addressed.
const ENTITY_NOT_FOUND: &str = "EntityNotFoundException";
fn database_not_found(name: &str) -> String {
    format!("Database {name} not found.")
}

/// How many clock-driven passes a settling stack, or a cleanup this suite is waiting on, is
/// given. Generous: what the suite waits for is the CONDITION, and each pass makes every
/// transition the store owes due NOW rather than waiting for it, so a slower host takes no
/// longer.
const SETTLE_PASSES: usize = 32;

/// CloudFormation and AWS Glue over ONE shared engine, as `core/router/src/lib.rs` mounts them —
/// so the databases a stack creates are the databases this suite's own AWS Glue calls reach.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_glue_awsglue::EmulatedService::new(
        Arc::clone(&engine),
    ));
    (router, engine)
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
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One request member, as the pair [`cloudformation`] takes.
fn member(key: &str, value: &str) -> (String, String) {
    (key.to_string(), value.to_string())
}

/// The `Parameters` members a call carries for the one parameter these templates declare, indexed
/// from 1 as an AWS SDK sends them.
fn parameter(value: &str) -> Vec<(String, String)> {
    vec![
        member("Parameters.member.1.ParameterKey", PARAMETER),
        member("Parameters.member.1.ParameterValue", value),
    ]
}

/// One AWS Glue operation (`sigv4Name: glue`, service shape `AWSGlue`, which speaks
/// `awsJson1_1`).
async fn glue(router: &MultiServiceRouter, operation: &str, request: &Value) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("glue.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSGlue.{operation}"))
        .header("authorization", authorization("glue"))
        .body(Bytes::from(request.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// The error code and message an awsJson answer carries, as a client branches on them.
fn refusal(body: &Value) -> (String, String) {
    (
        body.get("__type")
            .and_then(Value::as_str)
            .map(|code| code.rsplit('#').next().unwrap_or(code).to_string())
            .unwrap_or_default(),
        body.get("Message")
            .or_else(|| body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    )
}

/// What `GetDatabase` answers for the database `name`.
async fn get_database(router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    glue(router, "GetDatabase", &json!({ "Name": name })).await
}

/// The `Description` AWS Glue reports for the database `name`, or `None` when that service no
/// longer holds it.
async fn held_description(router: &MultiServiceRouter, name: &str) -> Option<String> {
    let (status, answered) = get_database(router, name).await;
    if status != 200 {
        return None;
    }
    Some(
        answered
            .pointer("/Database/Description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    )
}

/// The names of the tables AWS Glue holds INSIDE the database `name`, as a client that created
/// one there reads them back; `None` when that service no longer holds the database at all.
async fn tables_in(router: &MultiServiceRouter, name: &str) -> Option<Vec<String>> {
    let (status, answered) = glue(router, "GetTables", &json!({ "DatabaseName": name })).await;
    if status != 200 {
        return None;
    }
    Some(
        answered
            .get("TableList")
            .and_then(Value::as_array)
            .map(|tables| {
                tables
                    .iter()
                    .map(|table| {
                        table
                            .get("Name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default(),
    )
}

/// `GetDatabase` for `name` once AWS Glue no longer holds it, or the last answer read when
/// nothing removed it inside [`SETTLE_PASSES`] clock-driven passes.
///
/// The cleanup phase of a replacement is carried out by the next operation of the stack's own
/// service that can reach the owning one, so the database is gone once that pass has reached it:
/// what is waited for is the CONDITION, looked at again until it holds.
async fn database_gone(
    case: &str,
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    name: &str,
) -> (u16, Value) {
    for _ in 0..SETTLE_PASSES {
        let answered = get_database(router, name).await;
        if answered.0 != 200 {
            return answered;
        }
        settle_the_stacks(router, engine, case).await;
    }
    panic!("case {case:?}: AWS Glue still held the database {name:?}, so nothing deleted it");
}

/// Poll `DescribeStacks` the way a client's waiter does and answer the `StackStatus` the stack
/// SETTLED on — the first status that is not an operation in flight. Each pass makes every
/// transition the store owes due NOW and then reads, so the case drives the stack's own clock
/// rather than waiting for it.
async fn settled_status(
    case: &str,
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    stack: &str,
) -> String {
    let mut seen: Vec<String> = Vec::new();
    for _ in 0..SETTLE_PASSES {
        settle_the_stacks(router, engine, case).await;
        let (code, body) =
            cloudformation(router, "DescribeStacks", &[member("StackName", stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStacks({stack}) must answer 200, got {code} {body}"
        );
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reported.is_empty() && !reported.ends_with(IN_FLIGHT_SUFFIX) {
            return reported;
        }
        if seen.last().map(String::as_str) != Some(reported.as_str()) {
            seen.push(reported);
        }
    }
    panic!("case {case:?}: expected {stack} to settle, saw {seen:?}");
}

/// The `PhysicalResourceId` the stack records for the database right now.
async fn recorded_physical_id(case: &str, router: &MultiServiceRouter, stack: &str) -> String {
    let (code, body) = cloudformation(
        router,
        "DescribeStackResource",
        &[
            member("StackName", stack),
            member("LogicalResourceId", LOGICAL_ID),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: the database's record must be readable, got {code} {body}"
    );
    opt_element(&body, "PhysicalResourceId").unwrap_or_default()
}

/// One stack event, reduced to the members this suite reads.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Event {
    logical_id: String,
    physical_id: String,
    status: String,
    reason: String,
    token: String,
}

/// Every event the stack has recorded for [`LOGICAL_ID`] under the `ClientRequestToken` `token`,
/// OLDEST FIRST, read across EVERY page — the events of exactly one operation, which is what
/// that member is for: "all events triggered by a given stack operation are assigned the same
/// client request token, which you can use to track operations".
///
/// `DescribeStackEvents` answers "events … with the most recently added events first" and is
/// `@paginated`, so the pages are followed through their `NextToken` and the whole stream is
/// reversed — exactly what a client's paginator hands its caller.
async fn operation_events(
    case: &str,
    router: &MultiServiceRouter,
    stack: &str,
    token: &str,
) -> Vec<Event> {
    let mut events: Vec<Event> = Vec::new();
    let mut page: Option<String> = None;
    loop {
        let mut request = vec![member("StackName", stack)];
        if let Some(page) = &page {
            request.push(member("NextToken", page));
        }
        let (code, body) = cloudformation(router, "DescribeStackEvents", &request).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStackEvents({stack}) must answer 200, got {code} {body}"
        );
        events.extend(
            members_of(&body)
                .into_iter()
                .map(|event| Event {
                    logical_id: opt_element(event, "LogicalResourceId").unwrap_or_default(),
                    physical_id: opt_element(event, "PhysicalResourceId").unwrap_or_default(),
                    status: opt_element(event, "ResourceStatus").unwrap_or_default(),
                    reason: opt_element(event, "ResourceStatusReason").unwrap_or_default(),
                    token: opt_element(event, "ClientRequestToken").unwrap_or_default(),
                })
                .filter(|event| event.logical_id == LOGICAL_ID && event.token == token),
        );
        page = opt_element(&body, "NextToken").filter(|page| !page.is_empty());
        if page.is_none() {
            break;
        }
    }
    events.reverse();
    events
}

/// The template one revision deploys: the database named by the parameter, carrying
/// `description` as the one member an in-place revision changes and `policy` as its
/// `UpdateReplacePolicy` when the row declares one.
///
/// The name lives at `DatabaseInput$Name` — the member `CreateDatabase` takes the database's
/// name as — and AWS Glue identifies a database by it and publishes no call that renames one, so
/// a revision asking for another name asks for a resource the database that exists cannot
/// become. `Description` and `Parameters` are members `UpdateDatabase` itself takes, so a
/// revision restating one of them is applied to the database that exists.
fn template(policy: Option<&str>, description: &str) -> String {
    let mut declaration = json!({
        "Type": "AWS::Glue::Database",
        "Properties": {
            "CatalogId": {"Ref": "AWS::AccountId"},
            "DatabaseInput": {
                "Name": {"Ref": PARAMETER},
                "Description": description,
                "Parameters": {"owner": "analytics"},
            },
        },
    });
    if let (Some(policy), Some(members)) = (policy, declaration.as_object_mut()) {
        members.insert(
            "UpdateReplacePolicy".to_string(),
            Value::String(policy.to_string()),
        );
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Parameters": {PARAMETER: {"Type": "String"}},
        "Resources": {LOGICAL_ID: declaration},
    })
    .to_string()
}

/// The description the create states, and the one an in-place revision restates.
const FIRST_DESCRIPTION: &str = "the orders catalog";
const REVISED_DESCRIPTION: &str = "the orders catalog, revised in place";

/// One row: the declaration's `UpdateReplacePolicy`, whether an in-place update of the same
/// database runs before the replacing one, and whether the replaced database must survive.
struct Row {
    case: &'static str,
    /// The segment this row's stack and database names are built from, so no two rows collide.
    /// Lower case: "for Hive compatibility, this is folded to lowercase when it is stored"
    /// (`DatabaseInput$Name`), so a lower-case name is the one the catalog keys and the stack
    /// publishes.
    slug: &'static str,
    /// `None` is a declaration that states no `UpdateReplacePolicy` at all.
    policy: Option<&'static str>,
    /// Whether the row first updates the database IN PLACE — restating only what
    /// `UpdateDatabase` takes — so the replacement is decided against a record an update already
    /// rewrote.
    in_place_first: bool,
    /// Whether the OLD database must outlive the replacement — true exactly for `Retain`.
    retains_the_old: bool,
}

/// The rows: every value `UpdateReplacePolicy` takes, and `Retain` reached both straight from
/// the create and through an in-place update of the same database.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a database replaced under UpdateReplacePolicy Retain",
            slug: "retain",
            policy: Some(RETAIN),
            in_place_first: false,
            retains_the_old: true,
        },
        Row {
            case: "a database replaced under UpdateReplacePolicy Retain after an in-place update \
                   of the same database",
            slug: "retainafterinplace",
            policy: Some(RETAIN),
            in_place_first: true,
            retains_the_old: true,
        },
        Row {
            case: "a database replaced under UpdateReplacePolicy Delete",
            slug: "delete",
            policy: Some(DELETE),
            in_place_first: false,
            retains_the_old: false,
        },
        Row {
            // "For resources that support snapshots, CloudFormation creates a snapshot for the
            // resource before deleting it" — AWS Glue takes no snapshot of a catalog database,
            // so there is none to take and the old database is deleted.
            case: "a database replaced under UpdateReplacePolicy Snapshot, a type its service \
                   takes no snapshot of",
            slug: "snapshot",
            policy: Some(SNAPSHOT),
            in_place_first: false,
            retains_the_old: false,
        },
        Row {
            case: "a database replaced with no UpdateReplacePolicy declared",
            slug: "default",
            policy: None,
            in_place_first: false,
            retains_the_old: false,
        },
    ]
}

/// RULE: see the module header — a replacement is reported as the UPDATE's own, announced with
/// CloudFormation's replacement sentence, and the old physical resource's fate, together with
/// the tables inside it, is its own `UpdateReplacePolicy`.
#[tokio::test]
async fn a_replaced_glue_database_is_reported_as_an_update_and_retained_when_asked() {
    for row in rows() {
        let Row {
            case,
            slug,
            policy,
            in_place_first,
            retains_the_old,
        } = row;
        let (router, engine) = emulator();
        let stack = format!("glue-database-replacement-{slug}");
        let first = format!("gluereplacement{slug}first");
        let second = format!("gluereplacement{slug}second");
        let created_token = format!("{slug}-create");
        let in_place_token = format!("{slug}-in-place");
        let replacing_token = format!("{slug}-replace");
        let deleting_token = format!("{slug}-delete");

        // The revision that CREATES the database, under the first name.
        let mut members = vec![
            member("StackName", &stack),
            member("TemplateBody", &template(policy, FIRST_DESCRIPTION)),
            member("ClientRequestToken", &created_token),
        ];
        members.extend(parameter(&first));
        let (code, answer) = cloudformation(&router, "CreateStack", &members).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the create must be accepted, got {code} {answer}"
        );
        let stack_id = opt_element(&answer, "StackId").unwrap_or_default();
        assert!(
            !stack_id.is_empty(),
            "case {case:?}: expected CreateStack to report a StackId, got {answer}"
        );
        let created = settled_status(case, &router, &engine, &stack).await;
        assert_eq!(
            created, CREATE_COMPLETE,
            "case {case:?}: expected the create to complete, got {created:?}"
        );
        assert_eq!(
            held_description(&router, &first).await.as_deref(),
            Some(FIRST_DESCRIPTION),
            "case {case:?}: expected AWS Glue to hold the database {first:?} after the create"
        );

        // A CLIENT's own table inside the database the stack made: metadata the stack never
        // recorded, which is what a skipped delete is there to preserve.
        let (code, answered) = glue(
            &router,
            "CreateTable",
            &json!({
                "DatabaseName": &first,
                "TableInput": {
                    "Name": PROBE_TABLE,
                    "TableType": "EXTERNAL_TABLE",
                    "StorageDescriptor": {
                        "Columns": [{"Name": "order_id", "Type": "bigint"}],
                    },
                },
            }),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the client's table must be created in {first:?}, got {code} \
             {answered}"
        );
        assert_eq!(
            tables_in(&router, &first).await,
            Some(vec![PROBE_TABLE.to_string()]),
            "case {case:?}: expected AWS Glue to hold the client's table in {first:?}"
        );

        // The IN-PLACE revision a row asks for first: it restates only what `UpdateDatabase`
        // takes, so the database that exists is reconfigured — its physical id stands still, its
        // events carry no replacement sentence, and nothing is deleted.
        if in_place_first {
            let mut in_place = vec![
                member("StackName", &stack),
                member("TemplateBody", &template(policy, REVISED_DESCRIPTION)),
                member("ClientRequestToken", &in_place_token),
            ];
            in_place.extend(parameter(&first));
            let (code, answer) = cloudformation(&router, "UpdateStack", &in_place).await;
            assert_eq!(
                code, 200,
                "case {case:?}: the in-place update must be accepted, got {code} {answer}"
            );
            let updated = settled_status(case, &router, &engine, &stack).await;
            assert_eq!(
                updated, UPDATE_COMPLETE,
                "case {case:?}: expected the in-place update to complete, got {updated:?}"
            );
            let recorded = recorded_physical_id(case, &router, &stack).await;
            assert_eq!(
                recorded, first,
                "case {case:?}: expected the in-place update to keep {first:?} as the database's \
                 physical id, got {recorded:?}"
            );
            let reported = operation_events(case, &router, &stack, &in_place_token).await;
            let announced: Vec<&Event> = reported
                .iter()
                .filter(|event| event.reason == REPLACEMENT_REASON)
                .collect();
            assert!(
                announced.is_empty(),
                "case {case:?}: expected the in-place update to announce no replacement, got \
                 {announced:?}"
            );
            assert_eq!(
                reported
                    .iter()
                    .map(|event| event.status.as_str())
                    .collect::<Vec<&str>>(),
                vec![UPDATE_IN_PROGRESS, UPDATE_COMPLETE],
                "case {case:?}: expected the in-place update to report the database once in \
                 progress and once complete, got {reported:?}"
            );
            assert_eq!(
                held_description(&router, &first).await.as_deref(),
                Some(REVISED_DESCRIPTION),
                "case {case:?}: expected AWS Glue to hold the revised definition of {first:?}"
            );
            assert_eq!(
                tables_in(&router, &first).await,
                Some(vec![PROBE_TABLE.to_string()]),
                "case {case:?}: expected the in-place update to leave the client's table in \
                 {first:?}"
            );
        }
        let description_in_force = if in_place_first {
            REVISED_DESCRIPTION
        } else {
            FIRST_DESCRIPTION
        };

        // The REPLACING revision: another name, which is a value the database that exists cannot
        // take, so CloudFormation creates a new database for the same logical id and the old
        // one's fate is its own attribute.
        let mut replacing = vec![
            member("StackName", &stack),
            member("UsePreviousTemplate", "true"),
            member("ClientRequestToken", &replacing_token),
        ];
        replacing.extend(parameter(&second));
        let (code, answer) = cloudformation(&router, "UpdateStack", &replacing).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the replacement must be accepted, got {code} {answer}"
        );
        let updated = settled_status(case, &router, &engine, &stack).await;
        assert_eq!(
            updated, UPDATE_COMPLETE,
            "case {case:?}: expected the replacing update to complete, got {updated:?}"
        );

        // The stack publishes the database that replaced the old one, and AWS Glue holds it with
        // the definition in force — and with none of the old database's tables, because it is
        // another database rather than the one that was renamed.
        let recorded = recorded_physical_id(case, &router, &stack).await;
        assert_eq!(
            recorded, second,
            "case {case:?}: expected the stack to record the replacement {second:?}, got \
             {recorded:?}"
        );
        assert_eq!(
            held_description(&router, &second).await.as_deref(),
            Some(description_in_force),
            "case {case:?}: expected AWS Glue to hold the replacement {second:?} with the \
             definition in force"
        );
        assert_eq!(
            tables_in(&router, &second).await,
            Some(Vec::new()),
            "case {case:?}: expected the replacement {second:?} to hold no table of its own"
        );

        // The replacement is reported as the UPDATE's own: announced with the replacement
        // sentence, concluded `UPDATE_COMPLETE` under the NEW physical id, and nothing about this
        // logical id is reported as a CREATE.
        let reported = operation_events(case, &router, &stack, &replacing_token).await;
        let created_family: Vec<&Event> = reported
            .iter()
            .filter(|event| event.status.starts_with(CREATE_FAMILY))
            .collect();
        assert!(
            created_family.is_empty(),
            "case {case:?}: expected no CREATE_* event for a resource the update replaced, got \
             {created_family:?}"
        );
        let updates: Vec<&Event> = reported
            .iter()
            .filter(|event| event.status.starts_with(UPDATE_FAMILY))
            .collect();
        let announced: Vec<(&str, &str)> = vec![
            (UPDATE_IN_PROGRESS, REPLACEMENT_REASON),
            (UPDATE_IN_PROGRESS, CREATION_INITIATED),
            (UPDATE_COMPLETE, ""),
        ];
        assert_eq!(
            updates
                .iter()
                .map(|event| (event.status.as_str(), event.reason.as_str()))
                .collect::<Vec<(&str, &str)>>(),
            announced,
            "case {case:?}: expected the replacement to be announced, initiated and completed as \
             {announced:?}, got {reported:?}"
        );
        // The physical id the replacement PUBLISHES is the new one, from the event that reports
        // the create reached the provisioner onwards. The event that merely ANNOUNCES the
        // replacement is not asserted on: which id a client reads there is not part of the rule,
        // so pinning it would pin this emulator's shape rather than the behaviour.
        assert_eq!(
            updates
                .iter()
                .skip(1)
                .map(|event| event.physical_id.as_str())
                .collect::<Vec<&str>>(),
            vec![second.as_str(), second.as_str()],
            "case {case:?}: expected the replacement to be initiated and completed under the new \
             physical id {second:?}, got {updates:?}"
        );

        // What the cleanup phase did with the OLD physical resource, as the event stream reports
        // it: the statuses the policy owes against the old name, in order, and nothing else.
        let about_the_old: Vec<&Event> = reported
            .iter()
            .filter(|event| event.physical_id == first)
            .collect();
        let owed: Vec<&str> = if retains_the_old {
            vec![DELETE_SKIPPED]
        } else {
            vec![DELETE_IN_PROGRESS, DELETE_COMPLETE]
        };
        assert_eq!(
            about_the_old
                .iter()
                .map(|event| event.status.as_str())
                .collect::<Vec<&str>>(),
            owed,
            "case {case:?}: expected the cleanup of {first:?} to report {owed:?} and nothing \
             else, got {reported:?}"
        );
        let concluded_cleanup = about_the_old
            .last()
            .expect("the cleanup reports a conclusion");
        assert_eq!(
            concluded_cleanup.reason, "",
            "case {case:?}: expected {} on {first:?} to carry no reason, got \
             {concluded_cleanup:?}",
            concluded_cleanup.status
        );
        let failures: Vec<&Event> = reported
            .iter()
            .filter(|event| event.status == DELETE_FAILED)
            .collect();
        assert!(
            failures.is_empty(),
            "case {case:?}: expected no failed deletion in the replacing update, got {failures:?}"
        );

        // ...and as AWS Glue itself answers: the database the update replaced is exactly where
        // its attribute leaves it, with the client's table still inside it where it was kept.
        if retains_the_old {
            assert_eq!(
                held_description(&router, &first).await.as_deref(),
                Some(description_in_force),
                "case {case:?}: expected AWS Glue to still hold the retained database {first:?} \
                 as the update left it"
            );
            assert_eq!(
                tables_in(&router, &first).await,
                Some(vec![PROBE_TABLE.to_string()]),
                "case {case:?}: expected the retained database {first:?} to keep the client's \
                 table"
            );
        } else {
            let (status, gone) = database_gone(case, &router, &engine, &first).await;
            assert_eq!(
                (status, refusal(&gone)),
                (400, (ENTITY_NOT_FOUND.to_string(), database_not_found(&first))),
                "case {case:?}: expected GetDatabase on the replaced database {first:?} to \
                 answer 400 {ENTITY_NOT_FOUND}, got {status} with body {gone}"
            );
            assert_eq!(
                tables_in(&router, &first).await,
                None,
                "case {case:?}: expected the deleted database {first:?} to answer for no table"
            );
        }

        // A retained resource outlives the STACK as well: the stack released it, so its own
        // deletion owes no call about it, while the replacement it still manages is deleted.
        let (code, answer) = cloudformation(
            &router,
            "DeleteStack",
            &[
                member("StackName", &stack),
                member("ClientRequestToken", &deleting_token),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the deletion must be accepted, got {code} {answer}"
        );
        let deleted = settled_status(case, &router, &engine, &stack_id).await;
        assert_eq!(
            deleted, DELETE_COMPLETE,
            "case {case:?}: expected the stack's deletion to complete, got {deleted:?}"
        );
        let (status, gone) = database_gone(case, &router, &engine, &second).await;
        assert_eq!(
            (status, refusal(&gone)),
            (
                400,
                (ENTITY_NOT_FOUND.to_string(), database_not_found(&second))
            ),
            "case {case:?}: expected the stack's own deletion to delete {second:?}, got {status} \
             with body {gone}"
        );
        assert_eq!(
            tables_in(&router, &first).await,
            retains_the_old.then(|| vec![PROBE_TABLE.to_string()]),
            "case {case:?}: expected the replaced database {first:?} to {} the stack's deletion \
             with the client's table",
            if retains_the_old {
                "outlive"
            } else {
                "have been gone before"
            }
        );
    }
}
