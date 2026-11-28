// SPDX-License-Identifier: CC0-1.0

//! `ImportSourceSpecification`: the one property of `AWS::DynamoDB::Table` that is not applied
//! to a table the create made, but a DIFFERENT create of the owning service.
//!
//! ## The rule this module implements
//!
//! A declared property the owning service puts into force through a call of its own is applied
//! by making THAT call ([`super::settings`] is the same rule for the properties applied to a
//! table that already exists). `ImportSourceSpecification` names a call that CREATES the
//! table — "imports table data from an S3 bucket", whose `TableCreationParameters` declare the
//! table the import fills (`smithy_query(query="operation",operation="ImportTable")`) — so a
//! declaration carrying it is created by `ImportTable` rather than `CreateTable`, and the table
//! a client then reads holds the items that source carried. There is no second call that fills
//! a table from S3 afterwards: a table created by `CreateTable` and one created by `ImportTable`
//! differ in their CONTENTS, which is why the property belongs to the create.
//!
//! Three consequences follow from the property being a member of a create and of no other call,
//! and all three are read from that one fact rather than special-cased:
//!
//! * the import's parameters carry the properties `TableCreationParameters` has members for
//!   ([`TABLE_CREATION_MEMBERS`]), and every OTHER declared property is put into force on the
//!   table the import created, by the call that owns it — the settings calls
//!   ([`super::settings`]), `UpdateTable` for the members it takes, `PutResourcePolicy` for the
//!   table's resource-based policy and `TagResource` for the tag set, exactly as the create's
//!   own path applies each of them;
//! * the property is WRITE-ONLY: no read of that service reports the source a table was filled
//!   from (`DescribeTable` carries no member for it), so a drift check reports nothing about it
//!   ([`super::actual_configuration`] reports what the reads answer and nothing else);
//! * and it is CREATE-ONLY: DynamoDB publishes no call that re-imports a table that exists, so a
//!   declaration naming another source asks for a DIFFERENT table — which CloudFormation
//!   replaces ([`crate::state::template::replacement_properties`] names the property for this
//!   type, which is what makes a change to it a replacement for an unnamed table and the
//!   refusal [`crate::state::custom_named_replacement`] words for a custom-named one).
//!
//! ## What the import's own outcome decides
//!
//! `ImportTable` is accepted and the TASK then reads the source, so what the task ran into is
//! reported on the import record rather than answered to the caller: a bucket that service
//! holds none of, a source the caller may not read, a source carrying an item the table could
//! not hold. A table filled with less than the declaration asked for is not a resource the
//! stack may report created — it is the shallow success this arm exists to avoid — so the
//! import's own outcome is READ back ([`failed_import`]) and a task that ended `FAILED` fails
//! the resource with that service's own failure code and sentence, the table the task created
//! being removed again first.

use serde_json::{Map, Value};

use super::{
    await_settled, call_json_rpc, declared_in, delete_table, describe, published_attributes,
    resource_policy, settings, sse_specification, storable_tags, stream_steps, tag_list,
    unapplied, update_request, update_table, value_at, Created, Refusal, AWS_JSON_1_0,
    DYNAMODB_SIGNING_NAME, DYNAMODB_TARGET_PREFIX, RESOURCE_ARN_MEMBER,
    SSE_SPECIFICATION_PROPERTY, TABLE_ARN_MEMBER, TABLE_NAME_PROPERTY, TAGS_PROPERTY,
};
use crate::state::StoredResource;

/// The property that declares the import, which is also what the type publishes it as.
pub(crate) const IMPORT_SOURCE_PROPERTY: &str = "ImportSourceSpecification";

/// The members of a declared `ImportSourceSpecification` that ARE `ImportTable`'s own body
/// members under the same name, so the declared value travels into the request as written.
///
/// Source: `ImportTable`'s member list
/// (`smithy_query(query="operation",operation="ImportTable")`), intersected with the members
/// the property publishes — which the type spells identically: the bucket, prefix and owner
/// the source objects are read from (`S3BucketSource`), the encoding they are read in
/// (`InputFormat`, `InputFormatOptions`) and the compression they are stored under
/// (`InputCompressionType`). A member outside this set would be dropped from a create that
/// answered success, so a declaration carrying one is refused
/// ([`refuse_unapplied_members`]).
const IMPORT_MEMBERS: &[&str] = &[
    "InputCompressionType",
    "InputFormat",
    "InputFormatOptions",
    "S3BucketSource",
];

/// The properties of the type that are members of the table the import DECLARES
/// (`TableCreationParameters`), named identically on both sides, so the declared value travels
/// into the import as written.
///
/// Source: `TableCreationParameters`' own members
/// (`smithy_query(query="shape",shape="TableCreationParameters")`), intersected with the
/// properties `AWS::DynamoDB::Table` publishes. The table's NAME addresses the create exactly as
/// it addresses `CreateTable` ([`super::create`]), and `SSESpecification` is a member of this
/// structure too, under the API's own spelling of its flag ([`super::sse_specification`]), so
/// both are carried beside this list.
const TABLE_CREATION_MEMBERS: &[&str] = &[
    "AttributeDefinitions",
    "BillingMode",
    "GlobalSecondaryIndexes",
    "KeySchema",
    "OnDemandThroughput",
    "ProvisionedThroughput",
];

/// The properties of the type that NO call of this service can put into force on a table an
/// import created.
///
/// A LOCAL secondary index can only be defined with the table — `UpdateTable` has no member
/// that adds one — and `TableCreationParameters` declares none, so a declaration that asks for
/// one beside an import asks for a table nothing can make. Refused rather than dropped, for the
/// reason every unapplied property of this type is ([`super::refuse_unapplied_properties`]).
const UNIMPORTABLE_PROPERTIES: &[&str] = &["LocalSecondaryIndexes"];

/// The member `ImportTable` takes the declaration of the table it creates under.
const TABLE_CREATION_PARAMETERS_MEMBER: &str = "TableCreationParameters";

/// The members an import's description carries: the task's own handle, the status it ended in,
/// the table it created, and the pair that says why a task did not finish.
///
/// Source: `ImportTableDescription`'s own members
/// (`smithy_query(query="shape",shape="ImportTableDescription")`).
const IMPORT_TABLE_DESCRIPTION_MEMBER: &str = "ImportTableDescription";
const IMPORT_ARN_MEMBER: &str = "ImportArn";
const IMPORT_STATUS_MEMBER: &str = "ImportStatus";
const TABLE_ID_MEMBER: &str = "TableId";
const FAILURE_CODE_MEMBER: &str = "FailureCode";
const FAILURE_MESSAGE_MEMBER: &str = "FailureMessage";

/// The `ImportStatus` values a task that did NOT import its source ends in, and the one a task
/// that did ends in (`smithy_query(query="shape",shape="ImportStatus")`: CANCELLED, CANCELLING,
/// COMPLETED, FAILED, IN_PROGRESS) — which is what fails the resource and what completes it. The
/// other two are a task still running, which establishes nothing about it yet.
const IMPORT_STATUS_COMPLETED: &str = "COMPLETED";
const FAILED_IMPORT_STATUSES: &[&str] = &["FAILED", "CANCELLED"];

/// The member `PutResourcePolicy` takes the policy document under
/// (`smithy_query(query="operation",operation="PutResourcePolicy")`): the call that attaches a
/// resource-based policy to a table that already exists, which is how an imported table gets
/// the one its declaration asks for — `TableCreationParameters` carries no member for it, while
/// `CreateTable` does.
const POLICY_MEMBER: &str = "Policy";

/// The code a create reached with no source declared, or one that could not establish what it
/// needs, is reported under: the fault is in this service rather than in the declaration or in
/// anything Amazon DynamoDB answered, which is the class an internal failure falls in
/// ([`super::super::in_process_calls`] reports a call it could not make under the same code).
const NO_IMPORT_DECLARED_CODE: &str = "InternalFailure";

/// The declared `ImportSourceSpecification`, or `None` where the declaration states none —
/// which is what says whether this arm's create or the plain `CreateTable` one applies.
pub(super) fn declared(properties: &Value) -> Option<&Value> {
    declared_in(properties, IMPORT_SOURCE_PROPERTY)
}

/// Hold a declaration carrying an import to what the import can really apply: every member of
/// the specification travels into the call ([`IMPORT_MEMBERS`]), and no property the import
/// path cannot put into force is dropped from a create that answered success
/// ([`UNIMPORTABLE_PROPERTIES`]).
///
/// Checked beside the type's own unapplied-property rule
/// ([`super::refuse_unapplied_properties`]), which is where it is read from.
pub(super) fn refuse_unapplied_members(
    properties: &Value,
    resource_type: &str,
) -> Result<(), Refusal> {
    let Some(specification) = declared(properties) else {
        return Ok(());
    };
    if let Value::Object(members) = specification {
        for member in members.keys() {
            if !IMPORT_MEMBERS.contains(&member.as_str()) {
                return Err(unapplied(
                    &format!("{IMPORT_SOURCE_PROPERTY}.{member}"),
                    resource_type,
                ));
            }
        }
    }
    for property in UNIMPORTABLE_PROPERTIES {
        if declared_in(properties, property).is_some() {
            return Err(unapplied(
                &format!("{property} of a table created by {IMPORT_SOURCE_PROPERTY}"),
                resource_type,
            ));
        }
    }
    Ok(())
}

/// Create the table an `AWS::DynamoDB::Table` whose declaration carries an
/// `ImportSourceSpecification` asks for, in Amazon DynamoDB itself — by the create that fills
/// it from the source, so a client that deployed the stack reads the items of that prefix out
/// of the table the stack published.
///
/// `Err` is the owning service's own refusal of the import, or the failure its TASK ran into
/// ([`failed_import`]): either way the resource fails with that service's words, and no table
/// filled with less than the declaration asked for is left behind.
pub(super) async fn create(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let Some(specification) = declared(&resource.properties) else {
        // Reached only through [`super::create`], which asks this of the same declaration — so
        // a declaration without a source is a resource NOTHING here created, reported as the
        // failure it is rather than as a create that made no table.
        return Err(Refusal {
            code: NO_IMPORT_DECLARED_CODE.to_string(),
            message: format!("{IMPORT_SOURCE_PROPERTY} is not declared"),
        });
    };
    let table_name = resource.physical_resource_id.as_str();
    let answered = call_json_rpc(
        ctx,
        DYNAMODB_SIGNING_NAME,
        region,
        AWS_JSON_1_0,
        &format!("{DYNAMODB_TARGET_PREFIX}.ImportTable"),
        &import_request(specification, &resource.properties, table_name),
    )
    .await?;
    let description = answered.get(IMPORT_TABLE_DESCRIPTION_MEMBER);
    let import_arn = description
        .and_then(|description| description.get(IMPORT_ARN_MEMBER))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let imported_table_id = description
        .and_then(|description| description.get(TABLE_ID_MEMBER))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    // The TAGS first, on the table the import is creating: `TableCreationParameters` carries no
    // `Tags` member while `CreateTable` does, and a tag write of this service "is eventually
    // consistent" — its reader sees the set one propagation span later, the same span the new
    // table is reported `CREATING` for — so writing them now is what makes the declared set
    // readable when the table itself is, exactly as the set a `CreateTable` seeds becomes
    // readable the instant that table becomes active.
    let arn = description
        .and_then(|description| description.get(TABLE_ARN_MEMBER))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if let Err(refusal) = apply_the_tags(ctx, region, &arn, resource, propagated).await {
        let _ = delete_table(ctx, region, table_name).await;
        return Err(refusal);
    }
    // The task is reported running for the same window that service reports the table it
    // creates in — "the table an import creates is ready exactly when the import that fills it
    // has finished" — so its outcome is read once that service reports the table settled,
    // exactly as every other call this arm makes on a new table is
    // ([`super::await_settled`]).
    await_settled(ctx, region, table_name).await;
    if let Some(failure) = failed_import(ctx, region, &import_arn).await? {
        // The table the failed task created is not the table the declaration asked for, so it
        // is removed again before the failure is reported — exactly as a create whose declared
        // settings this service refused undoes its own table ([`super::create`]). A task that
        // failed on the NAME created no table: the one holding that name is another import's,
        // which this deployment must not take away, and the table ids are what tell them apart.
        if created_the_table(ctx, region, table_name, &imported_table_id).await {
            let _ = delete_table(ctx, region, table_name).await;
        }
        return Err(failure);
    }
    // Everything the import's own parameters did not carry is now put into force on the table
    // that exists, by the call that owns it — the same calls the plain create makes, against the
    // configuration the import left the table in ([`imported_configuration`]). Boxed for the
    // reason the call into this module is: it awaits a chain of calls of its own.
    if let Err(refusal) = Box::pin(apply_the_rest(ctx, region, resource)).await {
        // A table configured with less than its declaration asked for is not a resource the
        // stack may report created either.
        let _ = delete_table(ctx, region, table_name).await;
        return Err(refusal);
    }
    // The attributes the type publishes are read off that service's own description of the
    // table the import created: `ImportTable` answers the import's description, which carries
    // the table's ARN and no stream ARN at all, while the attributes of the resource are the
    // ones a `DescribeTable` reports for the table as it now stands.
    Ok(Created::attributes(published_attributes(
        describe(ctx, region, table_name).await?.as_ref(),
    )))
}

/// The `ImportTable` body for one declaration: the source as the specification declares it, and
/// the table the import creates, declared under the identifier CloudFormation decided for the
/// resource.
fn import_request(specification: &Value, properties: &Value, table_name: &str) -> Value {
    let mut request = Map::new();
    for member in IMPORT_MEMBERS {
        if let Some(value) = declared_in(specification, member) {
            request.insert((*member).to_string(), value.clone());
        }
    }
    request.insert(
        TABLE_CREATION_PARAMETERS_MEMBER.to_string(),
        table_creation_parameters(properties, table_name),
    );
    Value::Object(request)
}

/// The `TableCreationParameters` of that call: the table is created under the identifier the
/// resource publishes — "Ref returns the table name" — and carries every declared property the
/// structure has a member for.
fn table_creation_parameters(properties: &Value, table_name: &str) -> Value {
    let mut parameters = Map::new();
    parameters.insert(
        TABLE_NAME_PROPERTY.to_string(),
        Value::String(table_name.to_string()),
    );
    for member in TABLE_CREATION_MEMBERS {
        if let Some(value) = declared_in(properties, member) {
            parameters.insert((*member).to_string(), value.clone());
        }
    }
    if let Some(specification) = sse_specification(properties) {
        parameters.insert(SSE_SPECIFICATION_PROPERTY.to_string(), specification);
    }
    Value::Object(parameters)
}

/// The configuration the import left the table in, in the form a declaration states it: the
/// properties the import's own parameters carried ([`table_creation_parameters`]) and no other.
///
/// This is the IN-FORCE side of what is left to apply: a property the import carried is already
/// what the declaration asks for, and every other declared property is a change from the state
/// `ImportTable` leaves a new table in — which is the state `CreateTable` leaves one in as
/// well, since neither call carries those members.
fn imported_configuration(properties: &Value) -> Value {
    let mut in_force = Map::new();
    for member in TABLE_CREATION_MEMBERS {
        if let Some(value) = declared_in(properties, member) {
            in_force.insert((*member).to_string(), value.clone());
        }
    }
    if let Some(value) = declared_in(properties, SSE_SPECIFICATION_PROPERTY) {
        in_force.insert(SSE_SPECIFICATION_PROPERTY.to_string(), value.clone());
    }
    Value::Object(in_force)
}

/// Put every declared property the import's own parameters did not carry into force on the
/// table it created, through the call that owns each of them.
///
/// The settings first, then the members `UpdateTable` takes — each of those calls leaves the
/// table in the window that service refuses a further change in, which [`super::update_table`]
/// waits out — then the table's resource-based policy. The tag set is written before this, on
/// the table the import is still creating ([`apply_the_tags`]).
async fn apply_the_rest(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let table_name = resource.physical_resource_id.as_str();
    let in_force = imported_configuration(&resource.properties);
    // Nothing of these is in force on a table an import has just created, so every declared one
    // is applied from off, exactly as it is on a table `CreateTable` has just made.
    let setting_calls = settings::calls(None, &resource.properties).unwrap_or_default();
    if !setting_calls.is_empty() {
        settings::apply(ctx, region, table_name, &setting_calls).await?;
    }
    // Every member in force here came out of THIS declaration, so no member of the call is one
    // the declaration dropped: the request is what takes the table from what the import created
    // to what the whole declaration asks for.
    let request = update_request(&in_force, &resource.properties).unwrap_or_default();
    for specification in stream_steps(&in_force, &resource.properties) {
        let mut body = Map::new();
        body.insert(
            super::STREAM_SPECIFICATION_PROPERTY.to_string(),
            specification,
        );
        update_table(ctx, region, table_name, body).await?;
    }
    if !request.is_empty() {
        update_table(ctx, region, table_name, request).await?;
    }
    let Some(document) = resource_policy(&resource.properties) else {
        return Ok(());
    };
    // The policy is attached to the table by the call that writes one on a table that already
    // exists, addressed by the ARN that service reports for it: `TableCreationParameters`
    // carries no member for a policy, while `CreateTable` does.
    let arn = describe(ctx, region, table_name)
        .await?
        .as_ref()
        .and_then(|description| description.get(TABLE_ARN_MEMBER))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if arn.is_empty() {
        // Nothing for `PutResourcePolicy` to address, so the declared policy cannot be put: the
        // resource fails rather than being reported created without it.
        return Err(unestablished(TABLE_ARN_MEMBER.to_string()));
    }
    let mut request = Map::new();
    request.insert(RESOURCE_ARN_MEMBER.to_string(), Value::String(arn));
    request.insert(POLICY_MEMBER.to_string(), Value::String(document));
    call_json_rpc(
        ctx,
        DYNAMODB_SIGNING_NAME,
        region,
        AWS_JSON_1_0,
        &format!("{DYNAMODB_TARGET_PREFIX}.PutResourcePolicy"),
        &Value::Object(request),
    )
    .await?;
    Ok(())
}

/// Write the tag set a declared table ends up carrying onto the table the import is creating,
/// through the tagging call that writes one on a table that already exists.
///
/// `TableCreationParameters` carries no `Tags` member while `CreateTable` does, so this is where
/// an imported table's tags come from: the set the declaration asks for together with the ones
/// CloudFormation propagates, less the keys that service reserves ([`super::storable_tags`]).
/// A later deployment reconciles the same set through [`super::retag`].
///
/// Made while the table is still being created, because a tag write of this service is
/// eventually consistent — its reader reports the set one propagation span later, the span the
/// new table is reported creating for — so the declared tags are readable when the table is,
/// which is what a client reading the tags of a table its stack has just completed is answered.
async fn apply_the_tags(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    arn: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    let tags = storable_tags(&resource.properties, propagated);
    if tags.is_empty() {
        return Ok(());
    }
    if arn.is_empty() {
        // There is no resource for the tagging call to address, so the declared set cannot be
        // written: a table carrying less than its declaration asked for is not a created
        // resource.
        return Err(unestablished(TABLE_ARN_MEMBER.to_string()));
    }
    let mut request = Map::new();
    request.insert(
        RESOURCE_ARN_MEMBER.to_string(),
        Value::String(arn.to_string()),
    );
    request.insert(TAGS_PROPERTY.to_string(), tag_list(&tags));
    call_json_rpc(
        ctx,
        DYNAMODB_SIGNING_NAME,
        region,
        AWS_JSON_1_0,
        &format!("{DYNAMODB_TARGET_PREFIX}.TagResource"),
        &Value::Object(request),
    )
    .await?;
    Ok(())
}

/// The failure an import ENDED IN, as the refusal the resource fails with, or `None` where the
/// task imported its source.
///
/// Read through that service's own `DescribeImport`, which is where an accepted task reports
/// what it ran into: the code and the sentence are DynamoDB's, so what a failed resource's
/// event says is why the import did not finish. A task that was CANCELLED did not import its
/// source either, so it fails the resource the same way.
///
/// This read is the ONE thing that tells a table filled from the source from one left empty by
/// a task that could not read it, so an outcome it could not establish is NOT a created
/// resource: the read is made again while that service reports the task still running or still
/// being cancelled, and a budget that runs out — or a read that service refuses every time —
/// fails the resource with what it last answered. The budget is the one every wait on this
/// table has ([`super::SETTLED_CHECKS`]), and the task's own instant falls due inside it many
/// times over.
async fn failed_import(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    import_arn: &str,
) -> Result<Option<Refusal>, Refusal> {
    if import_arn.is_empty() {
        // The answer carried no handle for the task, so nothing can be asked about it.
        return Err(unestablished(IMPORT_ARN_MEMBER.to_string()));
    }
    let mut unanswered: Option<Refusal> = None;
    for _ in 0..super::SETTLED_CHECKS {
        let mut request = Map::new();
        request.insert(
            IMPORT_ARN_MEMBER.to_string(),
            Value::String(import_arn.to_string()),
        );
        match call_json_rpc(
            ctx,
            DYNAMODB_SIGNING_NAME,
            region,
            AWS_JSON_1_0,
            &format!("{DYNAMODB_TARGET_PREFIX}.DescribeImport"),
            &Value::Object(request),
        )
        .await
        {
            Ok(answered) => {
                if let Some(outcome) = import_outcome(&answered) {
                    return Ok(outcome);
                }
            }
            // One unanswered read is no evidence about the task, so it is asked again; the last
            // refusal is what the resource fails with if none of them answers.
            Err(refusal) => unanswered = Some(refusal),
        }
        ::tokio::time::sleep(super::SETTLED_CHECK_INTERVAL).await;
    }
    Err(unanswered.unwrap_or_else(|| unestablished(IMPORT_STATUS_MEMBER.to_string())))
}

/// What one `DescribeImport` answer establishes about the task: `Some(None)` for a task that
/// imported its source, `Some(Some(refusal))` for one that did not, and `None` where that
/// service reports the task still running — which establishes nothing yet.
fn import_outcome(answered: &Value) -> Option<Option<Refusal>> {
    let status = value_at(
        answered,
        &[IMPORT_TABLE_DESCRIPTION_MEMBER, IMPORT_STATUS_MEMBER],
    )
    .and_then(Value::as_str)
    .unwrap_or_default();
    if status == IMPORT_STATUS_COMPLETED {
        return Some(None);
    }
    if !FAILED_IMPORT_STATUSES.contains(&status) {
        return None;
    }
    let reported = |member: &str| {
        value_at(answered, &[IMPORT_TABLE_DESCRIPTION_MEMBER, member])
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let code = reported(FAILURE_CODE_MEMBER);
    Some(Some(Refusal {
        code: if code.is_empty() {
            status.to_string()
        } else {
            code
        },
        message: reported(FAILURE_MESSAGE_MEMBER),
    }))
}

/// The failure a create reports when something it needs could not be established at all: the
/// handle the import answered for its own task, the outcome that task reached, or the ARN the
/// calls that apply a declared property are addressed by.
///
/// The fault is in this service rather than in the declaration or in anything the owning
/// service answered, which is the class an internal failure falls in; what the resource must
/// never be is reported created with less than its declaration asked for.
fn unestablished(what: String) -> Refusal {
    Refusal {
        code: NO_IMPORT_DECLARED_CODE.to_string(),
        message: format!("the import of this table reported no {what}"),
    }
}

/// Whether the table that service holds under `table_name` is the one THIS import created,
/// judged on the identifier DynamoDB minted for it ("the table id corresponding to the table
/// created by import table process") — never on the name, which another import's table can
/// hold.
async fn created_the_table(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    table_name: &str,
    imported_table_id: &str,
) -> bool {
    if imported_table_id.is_empty() {
        return false;
    }
    describe(ctx, region, table_name)
        .await
        .ok()
        .flatten()
        .and_then(|description| {
            description
                .get(TABLE_ID_MEMBER)
                .and_then(Value::as_str)
                .map(|held| held == imported_table_id)
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What one `DescribeImport` answer establishes about the task: a task that imported its
    /// source completes the resource, one that did not fails it with that service's own code and
    /// sentence, and one still running establishes nothing yet.
    ///
    /// The rows span what the rule generalises over: each status the model declares, a failed
    /// task whose answer carries no code of its own, and an answer carrying no status at all.
    #[test]
    fn the_outcome_is_what_the_task_ended_in() {
        /// One row: the case, the description that service answered, and what it establishes —
        /// `None` for nothing yet, `Some(None)` for an import that finished, `Some(Some(code))`
        /// for one that did not.
        type Row = (&'static str, Value, Option<Option<&'static str>>);
        let answer = |description: Value| serde_json::json!({ "ImportTableDescription": description });
        let rows: &[Row] = &[
            (
                "a task that imported its source",
                answer(serde_json::json!({ "ImportStatus": "COMPLETED" })),
                Some(None),
            ),
            (
                "a task that failed, with its own code",
                answer(serde_json::json!({
                    "ImportStatus": "FAILED",
                    "FailureCode": "S3NoSuchBucket",
                    "FailureMessage": "The specified bucket does not exist",
                })),
                Some(Some("S3NoSuchBucket")),
            ),
            (
                "a task that failed carrying no code: the status it ended in",
                answer(serde_json::json!({ "ImportStatus": "FAILED" })),
                Some(Some("FAILED")),
            ),
            (
                "a task that was cancelled",
                answer(serde_json::json!({ "ImportStatus": "CANCELLED" })),
                Some(Some("CANCELLED")),
            ),
            (
                "a task still running",
                answer(serde_json::json!({ "ImportStatus": "IN_PROGRESS" })),
                None,
            ),
            (
                "a task still being cancelled",
                answer(serde_json::json!({ "ImportStatus": "CANCELLING" })),
                None,
            ),
            (
                "an answer carrying no status at all",
                answer(serde_json::json!({})),
                None,
            ),
        ];
        for (case, answered, expected) in rows {
            let outcome = import_outcome(answered);
            let reported = outcome
                .as_ref()
                .map(|failure| failure.as_ref().map(|refusal| refusal.code.as_str()));
            assert_eq!(
                reported, *expected,
                "case {case:?}: expected the outcome {expected:?}, got {outcome:?}"
            );
        }
    }

    /// The declaration of an imported table, as a template states one.
    fn declaration() -> Value {
        serde_json::json!({
            "AttributeDefinitions": [{ "AttributeName": "pk", "AttributeType": "S" }],
            "KeySchema": [{ "AttributeName": "pk", "KeyType": "HASH" }],
            "BillingMode": "PAY_PER_REQUEST",
            "SSESpecification": { "SSEEnabled": true },
            "TableClass": "STANDARD_INFREQUENT_ACCESS",
            "ImportSourceSpecification": {
                "S3BucketSource": { "S3Bucket": "exports", "S3KeyPrefix": "items/" },
                "InputFormat": "DYNAMODB_JSON",
                "InputCompressionType": "NONE",
            },
        })
    }

    /// The import's request carries the source as declared, and the table it creates under the
    /// identifier the resource publishes — with the encryption flag under the API's own
    /// spelling and no property the structure has no member for.
    #[test]
    fn the_import_declares_the_table_it_creates() {
        let properties = declaration();
        let specification = declared(&properties).expect("the declaration carries an import");
        let request = import_request(specification, &properties, "stack-Table-ABC123");
        assert_eq!(
            request,
            serde_json::json!({
                "S3BucketSource": { "S3Bucket": "exports", "S3KeyPrefix": "items/" },
                "InputFormat": "DYNAMODB_JSON",
                "InputCompressionType": "NONE",
                "TableCreationParameters": {
                    "TableName": "stack-Table-ABC123",
                    "AttributeDefinitions": [{ "AttributeName": "pk", "AttributeType": "S" }],
                    "KeySchema": [{ "AttributeName": "pk", "KeyType": "HASH" }],
                    "BillingMode": "PAY_PER_REQUEST",
                    "SSESpecification": { "Enabled": true },
                },
            }),
            "case {:?}: expected the import to declare the table it creates, got {request:?}",
            "a declared import source"
        );
    }

    /// What is left to apply after the import is every declared property its own parameters did
    /// not carry: the table class above reaches `UpdateTable`, and nothing the import already
    /// applied is called about again.
    #[test]
    fn the_remaining_properties_are_the_ones_the_import_did_not_carry() {
        let properties = declaration();
        let in_force = imported_configuration(&properties);
        let request = update_request(&in_force, &properties).expect("every member is declared");
        let carried: Vec<&String> = request.keys().collect();
        assert_eq!(
            carried,
            vec!["TableClass"],
            "case {:?}: expected only the properties the import did not carry, got {carried:?}",
            "a declared import source"
        );
    }

    /// A member of the specification this arm does not carry, and a property no call can put
    /// into force on an imported table, are refused rather than dropped — while the
    /// specification the type publishes is admitted.
    #[test]
    fn a_member_the_import_cannot_carry_is_refused() {
        let cases: &[(&str, Value, bool)] = &[
            ("the specification as the type publishes it", declaration(), true),
            (
                "a member of the specification nothing carries",
                serde_json::json!({
                    "ImportSourceSpecification": {
                        "S3BucketSource": { "S3Bucket": "exports" },
                        "InputFormat": "CSV",
                        "SomethingElse": true,
                    },
                }),
                false,
            ),
            (
                "a local secondary index beside an import",
                serde_json::json!({
                    "ImportSourceSpecification": {
                        "S3BucketSource": { "S3Bucket": "exports" },
                        "InputFormat": "CSV",
                    },
                    "LocalSecondaryIndexes": [{ "IndexName": "by-sk" }],
                }),
                false,
            ),
            (
                "a local secondary index on a table no import fills",
                serde_json::json!({
                    "KeySchema": [{ "AttributeName": "pk", "KeyType": "HASH" }],
                    "LocalSecondaryIndexes": [{ "IndexName": "by-sk" }],
                }),
                true,
            ),
        ];
        for (case, properties, admitted) in cases {
            let answer = refuse_unapplied_members(properties, super::super::DYNAMODB_TABLE);
            assert_eq!(
                answer.is_ok(),
                *admitted,
                "case {case:?}: expected the declaration to be admitted: {admitted}, got \
                 {answer:?}"
            );
        }
    }
}
