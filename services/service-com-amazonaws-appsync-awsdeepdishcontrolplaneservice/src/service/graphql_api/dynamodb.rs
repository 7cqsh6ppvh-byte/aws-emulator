// SPDX-License-Identifier: CC0-1.0

//! What a resolver step whose data source is of the `AMAZON_DYNAMODB` type DOES: it CALLS
//! Amazon DynamoDB with the request its request half returned, against the table the data
//! source was configured with (`DynamodbDataSourceConfig$tableName` and `awsRegion`).
//!
//! The request half of such a step returns the data source's own request object: an
//! `operation` naming the call to make and, beside it, the members that call takes — the
//! `key` of one item, the `attributeValues` of one to write, the `update` and `condition`
//! expressions, or the `query`/`filter` of a selection. Code written for the APPSYNC_JS
//! runtime may have that object BUILT for it rather than writing it out, by the DynamoDB
//! helper module AppSync publishes for exactly that ([`helpers`]). The result the response half
//! is then handed is what DynamoDB answered, with every attribute value UNMARSHALLED
//! ([`plain_value`]): a single-item operation answers the item itself, and `Query` and `Scan`
//! answer `items`, `nextToken` and `scannedCount`.
//!
//! A DELTA SYNC (`Sync`) is the operation of the same data source a client that holds a copy of
//! the data reads its CHANGES with: it answers the page of rows changed after the moment the
//! client last synced at — the tombstones a versioned delete left among them — beside the
//! `nextToken` that continues that page and the `startedAt` the client carries into its next
//! sync. The rows it selects on are the ones a versioned write stamps ([`versioned`]), so it is
//! served over the very table those writes went to.
//!
//! Three things make this a real call rather than a reported one:
//!
//! * the request reaches Amazon DynamoDB ITSELF — the in-process hop into this same emulator
//!   over the service's own wire form — so what a field resolves to is what that service's
//!   store holds, a write a field makes is readable by that service's own readers, and a
//!   refusal it answers (a condition that did not hold, a table that is not there) is reported
//!   to the field as that service worded it. The call is placed by the WIRE FORM rather than
//!   through an SDK client because the request object a resolver returns already carries its
//!   keys, items and expression values as DynamoDB's own attribute values: passing them
//!   through unchanged is what keeps the call the one the resolver asked for;
//! * the permissions that admit it are weighed FIRST, and the call is not made when they do
//!   not: under the caller's own if the data source
//!   uses them ("`useCallerCredentials`: Set to TRUE to use Amazon Cognito credentials with
//!   this data source"), where the principal the GraphQL request signed as has to be allowed
//!   the DynamoDB action on the table ([`super::caller::withholding`]); otherwise under the
//!   role the data source names, as every other calling data source of this endpoint is
//!   ([`super::data_source_role`]). A refusal is reported as the error class AWS words an
//!   unauthorized call with, and nothing is read or written;
//! * an operation this data source does not serve, and a request missing what its operation
//!   takes, is refused BEFORE the hop, so no half-built call reaches the table.
//!
//! A data source configured for VERSIONED items — "set to TRUE to use Conflict Detection and
//! Resolution with this data source" (`DynamodbDataSourceConfig$versioned`) — makes more of a
//! write than the one call: AppSync keeps the item's version and the time of its last change on
//! the item itself, a write whose stated version is not the stored one is a CONFLICT, and what
//! becomes of such a write is the resolution strategy the resolver configured ([`versioned`]).
//!
//! Nothing of the stored record is changed here: this module reads the data source's
//! configuration and calls another service.

use ::serde_json::{json, Map as JsonMap, Value as Json};

use super::caller::SignedCaller;
// The attribute names DynamoDB holds each type of value under, which is what an answer's own
// values are read back out of: the MARSHALLING half of that same table is what a request
// object is written with, so the names come from there rather than being stated twice.
use super::mapping_template::utilities::dynamodb::{
    BINARY, BINARY_SET, BOOLEAN, LIST, MAP, NULL, NUMBER, NUMBER_SET, STRING, STRING_SET,
};
use super::PlaneContext;

pub mod conditional;
pub mod delta_sync;
pub mod helpers;
pub mod transact;
pub mod versioned;

/// The `AMAZON_DYNAMODB` data source a step resolves against, as the step's own record
/// carries it.
#[derive(Debug, Clone, Copy)]
pub struct Configured<'a> {
    /// The data source's name, which an error of the step names it by.
    pub name: &'a str,
    /// `dynamodbConfig.tableName` — "The table name", the table every call of this data source
    /// is made against.
    pub table_name: Option<&'a str>,
    /// `dynamodbConfig.awsRegion` — "The Amazon Web Services Region" the table is in, or `None`
    /// for a data source that names none, whose table is read in the API's own Region.
    pub table_region: Option<&'a str>,
    /// `dynamodbConfig.useCallerCredentials` — "Set to TRUE to use Amazon Cognito credentials
    /// with this data source", which decides WHOSE permissions admit the call.
    pub use_caller_credentials: bool,
    /// `serviceRoleArn`, the role AppSync makes the call under where the data source does not
    /// use the caller's own credentials, or `None` for a data source that names none.
    pub service_role_arn: Option<&'a str>,
    /// `dynamodbConfig.versioned` — "Set to TRUE to use Conflict Detection and Resolution with
    /// this data source", which is what makes a write of this data source a VERSIONED one
    /// ([`versioned`]): AppSync keeps the item's version and the time of its last change on
    /// the item itself, and a write whose stated version is not the stored one is a conflict.
    pub versioned: bool,
    /// `dynamodbConfig.deltaSyncConfig.baseTableTTL` — "the number of minutes that an Item is
    /// stored in the data source", which is how long the row a versioned delete leaves behind
    /// is retained, and `0` for a data source that configures no delta sync at all.
    pub base_table_ttl: i64,
    /// `dynamodbConfig.deltaSyncConfig.deltaSyncTableName` — "The Delta Sync table name", the
    /// table every accepted write of a versioned data source logs its change to
    /// ([`delta_sync`]), and `None` for a data source configuring no delta sync.
    pub delta_sync_table: Option<&'a str>,
    /// `dynamodbConfig.deltaSyncConfig.deltaSyncTableTTL` — "The number of minutes that a Delta
    /// Sync log entry is stored in the Delta Sync table", which is how long one such record is
    /// kept, and `0` for a data source configuring no delta sync at all.
    pub delta_sync_table_ttl: i64,
}

/// Make the call `requested` asks for against `source`'s table and answer the result the
/// step's response half is handed, or what the step did not resolve with — a [`Refused`],
/// whose type is what the step's own `ctx.error.type` carries.
///
/// A BATCH or TRANSACTIONAL request is bounded BEFORE any of the per-entry work is done: the
/// call is built first ([`Call::wire_request`], which refuses a transaction past the number of
/// actions one such call carries and a batch past the tables one carries), and the permissions
/// below are weighed over the DISTINCT actions and tables the request names rather than over
/// its entries — so neither the weighing nor the hop can be multiplied by an entry count the
/// request chose.
pub async fn answered(
    context: &PlaneContext,
    source: &Configured<'_>,
    sync: &versioned::Syncing<'_>,
    caller: Option<&SignedCaller>,
    requested: &Json,
) -> Result<Json, Refused> {
    let Some(table) = source
        .table_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
    else {
        return Err(Refused::request(format!("{NO_TABLE} {}.", source.name)));
    };
    let operation = requested
        .get(OPERATION_MEMBER)
        .and_then(Json::as_str)
        .unwrap_or_default();
    let Some(call) = Call::named(operation) else {
        // A request stating no operation at all has left that field out; one naming a value
        // this data source does not serve has named an operation it cannot make. The two are
        // different faults of the request object, so each is refused as the one it is.
        return Err(Refused::request(if operation.trim().is_empty() {
            value_not_found(&[OPERATION_MEMBER])
        } else {
            unsupported_operation(operation)
        }));
    };
    // A delta SYNC reads the CHANGES the writes of a VERSIONED data source stamp onto its rows
    // ([`versioned::LAST_CHANGED_AT_ATTRIBUTE`]), so a data source that keeps no versions keeps
    // no changes to read: the operation is not one IT serves, whatever the request states.
    if call == Call::Sync && !source.versioned {
        return Err(Refused::request(unsupported_operation(operation)));
    }
    let region = source
        .table_region
        .map(str::trim)
        .filter(|region| !region.is_empty())
        .unwrap_or(&context.region);
    // A selection RESUMING from a token is built from the key that token stands for, which this
    // endpoint holds beside it ([`resuming`]). Only a selection reports a cursor at all, so only
    // a selection's request object carries one: for every other call `nextToken` is a member of
    // the caller's own item, which is left exactly as it was written.
    let resumed = call
        .selects()
        .then(|| resuming(context, requested))
        .transpose()?
        .flatten();
    let requested = resumed.as_ref().unwrap_or(requested);
    let body = call.wire_request(table, requested)?;
    // The call is made as a SESSION of the data source's role, so AppSync has to be able to TAKE
    // THAT ROLE ON before anything is read or written: a role whose trust policy withholds the
    // assume from this service makes no call at all, and the refusal is AppSync's OWN rather than
    // anything the table's service answered ([`super::data_source_role::unassumable`]).
    if let Some(refusal) = unassumable(context, source).await {
        return Err(Refused {
            message: refusal,
            error_type: super::data_source_role::UNAUTHORIZED_ERROR_TYPE.to_string(),
            data: None,
            document: None,
        });
    }
    // The permissions are weighed BEFORE the hop: a call they do not admit reads and writes
    // nothing, which is what lets a denied read leave the item it addressed untouched. A
    // BATCH call addresses the tables its own request names, so each of them is weighed.
    for (action, named) in call.weighed(table, requested) {
        let resource = ::engine::emulator_arn(
            ARN_SERVICE,
            region,
            &format!("{TABLE_RESOURCE_PREFIX}{named}"),
        );
        if let Some(refusal) = unauthorized(context, source, caller, &action, &resource).await {
            return Err(Refused {
                message: refusal,
                error_type: answered_error_type(ACCESS_DENIED_EXCEPTION),
                // A BATCH that was refused as a whole carried none of the items it addressed
                // out, which is what it REPORTS per table ([`batch_refusal_result`]).
                data: batch_refusal_result(call, &body).map(Box::new),
                document: None,
            });
        }
    }
    // A write through a data source configured for VERSIONED items is not the plain call: the
    // item's own version decides whether it is applied at all, and what it comes to is the
    // resolution strategy the resolver configured ([`versioned`]). Every other call — a read,
    // a selection, and the batches, which that detection is not defined over — is made as it
    // stands.
    // A write whose CONDITION did not hold is not reported before the row the key holds has
    // been compared with the row the write would have left, and before the conflict handler the
    // write names — where it names one — has decided what becomes of it ([`conditional`]). It
    // is the same comparison and the same handler whether the data source keeps versions or
    // not, so both paths are answered through [`write_made`].
    if let Some(write) = versioned::Write::of(call) {
        let made = write_made(context, source, sync, call, write, region, table, requested).await;
        let Err(mut refusal) = made else {
            return made;
        };
        if !conditional::condition_failed(&refusal) {
            return Err(refusal);
        }
        return match conditional::handed(context, sync, region, table, requested).await? {
            // The handler was shown the row the table holds, so the refusal it left the write
            // reports that row beside its sentence: the error of the field carries the item as
            // it stands, which is what a caller rebases its refused write onto.
            conditional::Verdict::Reject(held) => {
                if let Some(held) = held {
                    refusal.data = Some(Box::new(held));
                }
                Err(refusal)
            }
            conditional::Verdict::Discard(held) => Ok(held),
            // The write is made AGAIN from the mapping the handler stated, and what THAT write
            // comes to is what the field reports: a retry whose own condition does not hold is
            // refused as the write it is rather than handed back to the handler, so a handler
            // that keeps retrying never holds the field open.
            conditional::Verdict::Retry(restated) => {
                write_made(context, source, sync, call, write, region, table, &restated).await
            }
            // A mapping naming another item or another call is no retry of THIS write: nothing
            // is made again — neither the item the write addressed nor the one that mapping
            // named is touched — and the condition failure is reported as the failure a second
            // failure was met while handling ([`conditional::handling_failed`]).
            conditional::Verdict::Redirected => Err(conditional::handling_failed(&refusal)),
        };
    }
    let started_at = (call == Call::Sync).then(versioned::now_millis);
    let mut body = body;
    // A delta SYNC of a data source that keeps a log of its changes reads the CHANGES out of
    // that log rather than re-reading the rows the base table still holds ([`delta_sync`]).
    if call == Call::Sync {
        delta_sync::synced(source, table, requested, &mut body);
    }
    let answer = match called(context, region, call.target(), &body).await {
        Ok(answer) => answer,
        Err(refusal) => {
            // A TRANSACTION the called service CANCELLED reports one reason per entry beside
            // its sentence, and those reasons are what a response half reads to tell which
            // entry stopped the transaction ([`transact::cancelled`]): they are carried on as
            // the value the refusal reports, which is the step's own `ctx.result`.
            if call.transacts() {
                let document = refusal
                    .document
                    .as_deref()
                    .cloned()
                    .unwrap_or(Json::Null);
                if let Some(carried) = transact::cancelled(call, &document) {
                    return Err(Refused {
                        data: Some(Box::new(carried)),
                        ..refusal
                    });
                }
            }
            // And a BATCH the called service refused as a whole carried none of the items it
            // addressed out, which it reports per table in the same way
            // ([`batch_refusal_result`]).
            if let Some(carried) = batch_refusal_result(call, &body) {
                return Err(Refused {
                    data: Some(Box::new(carried)),
                    ..refusal
                });
            }
            return Err(refusal);
        }
    };
    let mut result = call.read_answer(requested, &body, &answer);
    // The cursor a SELECTION reports is the opaque token that continues it, never the key the
    // table answered as the one it stopped at ([`continued`]); no other call reports one.
    if call.selects() {
        continued(context, &mut result);
    }
    // A delta sync's page is reported with the moment that sync STARTED, which is the value a
    // client carries into its NEXT sync as `lastSync`. It is read before the page is, so a
    // write accepted while the page was being read is one the next sync still answers rather
    // than one neither page carries.
    if let (Some(started_at), Some(page)) = (started_at, result.as_object_mut()) {
        page.insert(STARTED_AT_MEMBER.to_string(), json!(started_at));
    }
    Ok(result)
}

/// Make the single-item write `write` against `table` and answer the result the step's response
/// half is handed.
///
/// The ONE place such a write is made, so a write the resolver asked for and the one a conflict
/// handler asked to be made again are made the same way: through the version comparison where
/// the data source keeps versions ([`versioned::written`]) and as the plain call where it does
/// not, with a condition that did not hold compared against the row the key holds before any
/// refusal is reported ([`conditional::absorbed`]).
///
/// The call is built from `requested` here rather than handed in, because a retry is made from
/// the request object the handler's mapping restated rather than the one the resolver returned.
#[allow(clippy::too_many_arguments)]
async fn write_made(
    context: &PlaneContext,
    source: &Configured<'_>,
    sync: &versioned::Syncing<'_>,
    call: Call,
    write: versioned::Write,
    region: &str,
    table: &str,
    requested: &Json,
) -> Result<Json, Refused> {
    let body = call.wire_request(table, requested)?;
    let made = if source.versioned {
        versioned::written(
            context,
            source,
            sync,
            &versioned::Asked {
                write,
                region,
                table,
                requested,
                body: &body,
            },
        )
        .await
    } else {
        called(context, region, call.target(), &body)
            .await
            .map(|answered| call.read_answer(requested, &body, &answered))
    };
    match made {
        Ok(result) => Ok(result),
        Err(refusal) => {
            conditional::absorbed(context, region, table, write, requested, &body, refusal).await
        }
    }
}

/// The sentence this call is refused with when AppSync may not TAKE ON the role it would be made
/// under, or `None` when nothing is known against the assume.
///
/// A data source that uses the CALLER's credentials assumes no role at all — "set to TRUE to use
/// Amazon Cognito credentials with this data source" — so there is no assume to weigh for it; one
/// that names no role names nothing to take on either. Everything else is the shared reading of a
/// data source's role ([`super::data_source_role::unassumable`]).
async fn unassumable(context: &PlaneContext, source: &Configured<'_>) -> Option<String> {
    if source.use_caller_credentials {
        return None;
    }
    super::data_source_role::unassumable(context, source.service_role_arn?).await
}

/// The sentence this call is refused with when the permissions in force do not admit it, or
/// `None` when they do.
///
/// WHOSE permissions those are is the data source's own configuration: the CALLER's where it
/// uses the caller's credentials, and the role it names otherwise. A data source that uses
/// caller credentials on a request that presented no AWS credentials at all has no principal
/// to weigh, which is a call it cannot make rather than one it may — an API may configure
/// `AWS_IAM` beside another provider, so a call of that other provider reaches such a data
/// source with no identity to act as.
async fn unauthorized(
    context: &PlaneContext,
    source: &Configured<'_>,
    caller: Option<&SignedCaller>,
    action: &str,
    resource: &str,
) -> Option<String> {
    if source.use_caller_credentials {
        let Some(caller) = caller else {
            return Some(NO_CALLER_CREDENTIALS.to_string());
        };
        let reason = super::caller::withholding(caller, action, resource)?;
        return Some(
            ::service_common::iam_authorization::not_authorized_by_identity_policy(
                &caller.principal(),
                action,
                resource,
                &reason,
            ),
        );
    }
    let role_arn = source.service_role_arn?;
    super::data_source_role::withheld(context, role_arn, action, resource).await
}

/// One call an `AMAZON_DYNAMODB` data source serves, as the request's own `operation` member
/// names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    GetItem,
    PutItem,
    UpdateItem,
    DeleteItem,
    Query,
    Scan,
    Sync,
    BatchGetItem,
    BatchPutItem,
    BatchDeleteItem,
    TransactGetItems,
    TransactWriteItems,
}

impl Call {
    /// The call `operation` names, or `None` for a value this data source does not serve.
    fn named(operation: &str) -> Option<Self> {
        match operation {
            GET_ITEM_OPERATION => Some(Self::GetItem),
            PUT_ITEM_OPERATION => Some(Self::PutItem),
            UPDATE_ITEM_OPERATION => Some(Self::UpdateItem),
            DELETE_ITEM_OPERATION => Some(Self::DeleteItem),
            QUERY_OPERATION => Some(Self::Query),
            SCAN_OPERATION => Some(Self::Scan),
            SYNC_OPERATION => Some(Self::Sync),
            BATCH_GET_ITEM_OPERATION => Some(Self::BatchGetItem),
            BATCH_PUT_ITEM_OPERATION => Some(Self::BatchPutItem),
            BATCH_DELETE_ITEM_OPERATION => Some(Self::BatchDeleteItem),
            TRANSACT_GET_ITEMS_OPERATION => Some(Self::TransactGetItems),
            TRANSACT_WRITE_ITEMS_OPERATION => Some(Self::TransactWriteItems),
            _ => None,
        }
    }

    /// The name a request object NAMES this call by, which is also how a refusal about the
    /// request names the operation it was made for.
    fn named_as(self) -> &'static str {
        match self {
            Self::GetItem => GET_ITEM_OPERATION,
            Self::PutItem => PUT_ITEM_OPERATION,
            Self::UpdateItem => UPDATE_ITEM_OPERATION,
            Self::DeleteItem => DELETE_ITEM_OPERATION,
            Self::Query => QUERY_OPERATION,
            Self::Scan => SCAN_OPERATION,
            Self::Sync => SYNC_OPERATION,
            Self::BatchGetItem => BATCH_GET_ITEM_OPERATION,
            Self::BatchPutItem => BATCH_PUT_ITEM_OPERATION,
            Self::BatchDeleteItem => BATCH_DELETE_ITEM_OPERATION,
            Self::TransactGetItems => TRANSACT_GET_ITEMS_OPERATION,
            Self::TransactWriteItems => TRANSACT_WRITE_ITEMS_OPERATION,
        }
    }

    /// Whether this call is the ONE DynamoDB transaction over the actions its request's own
    /// `transactItems` states ([`transact`]), rather than a call about the table the data
    /// source was configured with.
    fn transacts(self) -> bool {
        matches!(self, Self::TransactGetItems | Self::TransactWriteItems)
    }

    /// Whether this call answers a PAGE of a selection rather than items it addressed: the three
    /// calls that read as far as their limit takes them and report the cursor that continues
    /// them, which is also the only cursor a request of this data source carries.
    fn selects(self) -> bool {
        matches!(self, Self::Query | Self::Scan | Self::Sync)
    }

    /// Whether this call addresses MANY items across the tables its own request names, rather
    /// than one item of the table the data source was configured with.
    fn is_batch(self) -> bool {
        matches!(
            self,
            Self::BatchGetItem | Self::BatchPutItem | Self::BatchDeleteItem
        )
    }

    /// The DynamoDB operation this call makes, which is the name its own wire target carries
    /// and the name of the IAM action it performs ("Actions defined by Amazon DynamoDB").
    ///
    /// A batch operation of this data source is one DynamoDB call over many items: the two
    /// WRITE batches are both that service's `BatchWriteItem`, which takes a put and a delete
    /// request alike, and the read batch is its `BatchGetItem`. A delta SYNC is that service's
    /// `Scan` over the table the data source names: what it answers is the rows of that table
    /// whose last change is later than the moment the caller synced at, and that moment is a
    /// value of the rows themselves rather than of any key, so it is read by scanning the
    /// table and selecting on it ([`Self::wire_request`]).
    fn target(self) -> &'static str {
        match self {
            Self::GetItem => "GetItem",
            Self::PutItem => "PutItem",
            Self::UpdateItem => "UpdateItem",
            Self::DeleteItem => "DeleteItem",
            Self::Query => "Query",
            Self::Scan | Self::Sync => "Scan",
            Self::BatchGetItem => "BatchGetItem",
            Self::BatchPutItem | Self::BatchDeleteItem => "BatchWriteItem",
            Self::TransactGetItems => TRANSACT_GET_ITEMS_OPERATION,
            Self::TransactWriteItems => TRANSACT_WRITE_ITEMS_OPERATION,
        }
    }

    /// The IAM action that admits this call: the DynamoDB action namespace and the operation
    /// it performs.
    fn action(self) -> String {
        format!("{ACTION_NAMESPACE}:{}", self.target())
    }

    /// The tables this call addresses: the one the data source was configured with, and — for
    /// a BATCH call, which states its own tables — every table its request names.
    ///
    /// Each one is a table the permissions in force have to admit the call on, because each is
    /// a table the call reads or writes.
    fn tables(self, configured: &str, requested: &Json) -> Vec<String> {
        if self.transacts() {
            return transact::weighed(self, requested)
                .into_iter()
                .map(|(_, table)| table)
                .collect();
        }
        if !self.is_batch() {
            return vec![configured.to_string()];
        }
        batch_tables(requested, self)
            .map(|tables| tables.into_iter().map(|(name, _)| name).collect())
            .unwrap_or_default()
    }

    /// What the permissions in force are weighed over: the IAM action this call performs and
    /// the table it performs it on, one pair per table it addresses.
    ///
    /// A TRANSACTION performs a DIFFERENT action per entry — a put, an update, a delete or a
    /// check — on the table that entry names, so each pair is that entry's own
    /// ([`transact::weighed`]); every other call performs one action on every table it
    /// addresses.
    fn weighed(self, configured: &str, requested: &Json) -> Vec<(String, String)> {
        if self.transacts() {
            return transact::weighed(self, requested);
        }
        let action = self.action();
        self.tables(configured, requested)
            .into_iter()
            .map(|table| (action.clone(), table))
            .collect()
    }

    /// The request this call is made with, as DynamoDB's own input carries it, or the sentence
    /// the request object is refused with.
    ///
    /// Every attribute value travels EXACTLY as the resolver's request object carried it — a
    /// key, an item's values and the values an expression is parameterised by are already
    /// DynamoDB's own representation — and every other member is the one DynamoDB's input
    /// names for it.
    fn wire_request(self, table: &str, requested: &Json) -> Result<Json, Refused> {
        let mut input = JsonMap::new();
        // A batch call addresses the tables its own request names, so it carries no single
        // table at all; every other call is made against the configured one.
        if !self.is_batch() {
            input.insert(TABLE_NAME_INPUT.to_string(), Json::String(table.to_string()));
        } else if requested.get(CONDITION_MEMBER).is_some() {
            // No batched call holds over a CONDITION: each of its entries is carried out on
            // its own, so a request stating one states an element the operation does not take
            // rather than a guard anything would be held to.
            return Err(unsupported_element(&[CONDITION_MEMBER]).into());
        }
        match self {
            Self::GetItem => {
                input.insert(KEY_INPUT.to_string(), addressed_key(requested, self)?);
                carry_bool(&mut input, requested, CONSISTENT_READ_MEMBER, CONSISTENT_READ_INPUT)?;
                let projection = held_expression(requested, PROJECTION_MEMBER)?;
                projection.carry(&mut input, PROJECTION_EXPRESSION_INPUT);
            }
            Self::PutItem => {
                // The item PUT is the key the request addresses plus the values it carries,
                // which is the one item AppSync's `PutItem` request describes.
                input.insert(ITEM_INPUT.to_string(), written_item(requested, self.named_as())?);
                held_expression(requested, CONDITION_MEMBER)?
                    .carry(&mut input, CONDITION_EXPRESSION_INPUT);
            }
            Self::UpdateItem => {
                input.insert(KEY_INPUT.to_string(), addressed_key(requested, self)?);
                let update = expression(requested, UPDATE_MEMBER)?;
                if update.expression.is_none() {
                    return Err(requires_an_update(self.named_as()).into());
                }
                update.carry(&mut input, UPDATE_EXPRESSION_INPUT);
                held_expression(requested, CONDITION_MEMBER)?
                    .carry(&mut input, CONDITION_EXPRESSION_INPUT);
                // The result of an update is the item as it now stands, so the call asks for
                // the new values.
                input.insert(
                    RETURN_VALUES_INPUT.to_string(),
                    Json::String(ALL_NEW.to_string()),
                );
            }
            Self::DeleteItem => {
                input.insert(KEY_INPUT.to_string(), addressed_key(requested, self)?);
                held_expression(requested, CONDITION_MEMBER)?
                    .carry(&mut input, CONDITION_EXPRESSION_INPUT);
                // The result of a delete is the item as it was, so the call asks for the old
                // values.
                input.insert(
                    RETURN_VALUES_INPUT.to_string(),
                    Json::String(ALL_OLD.to_string()),
                );
            }
            Self::Query => {
                // A key condition is the one expression block a query cannot be made without: a
                // block STATED without its expression is refused as the incomplete block it is,
                // and a request stating no block at all is refused by the field it left out.
                let query = held_expression(requested, QUERY_MEMBER)?;
                if query.expression.is_none() {
                    return Err(value_not_found(&[QUERY_MEMBER, EXPRESSION_MEMBER]).into());
                }
                query.carry(&mut input, KEY_CONDITION_EXPRESSION_INPUT);
                held_expression(requested, FILTER_MEMBER)?
                    .carry(&mut input, FILTER_EXPRESSION_INPUT);
                carry_selection(&mut input, requested)?;
                carry_bool(&mut input, requested, SCAN_INDEX_FORWARD_MEMBER, SCAN_INDEX_FORWARD_INPUT)?;
            }
            Self::Scan => {
                held_expression(requested, FILTER_MEMBER)?
                    .carry(&mut input, FILTER_EXPRESSION_INPUT);
                carry_selection(&mut input, requested)?;
                // A PARALLEL scan is one segment of a whole: which segment it reads has no
                // meaning without how many there are, and how many there are has none without
                // which one this call reads, so a request stating one of the two alone is
                // refused rather than read as a scan of the whole table.
                let segment = stated(requested, SEGMENT_MEMBER).is_some();
                let total = stated(requested, TOTAL_SEGMENTS_MEMBER).is_some();
                if segment && !total {
                    return Err(SEGMENT_WITHOUT_TOTAL_SEGMENTS.to_string().into());
                }
                if total && !segment {
                    return Err(TOTAL_SEGMENTS_WITHOUT_SEGMENT.to_string().into());
                }
                carry_number(&mut input, requested, SEGMENT_MEMBER, SEGMENT_INPUT)?;
                carry_number(&mut input, requested, TOTAL_SEGMENTS_MEMBER, TOTAL_SEGMENTS_INPUT)?;
            }
            // A delta SYNC answers the rows that changed since the moment the caller last
            // synced at: `lastSync` is that moment in epoch milliseconds, and every write of a
            // versioned data source stamps the moment of the change onto the row itself
            // ([`versioned::LAST_CHANGED_AT_ATTRIBUTE`]), so the page is the table's rows
            // SELECTED on that attribute — the tombstones a versioned delete left among them,
            // which is how a client observes a removal. A request stating no such moment asks
            // for the whole table, which is the sync a client makes when it holds nothing yet.
            Self::Sync => {
                let mut selection = held_expression(requested, FILTER_MEMBER)?;
                if let Some(since) = changed_since(requested)? {
                    let name = format!("#{}Since", versioned::PLACEHOLDER_PREFIX);
                    let placeholder = format!(":{}Since", versioned::PLACEHOLDER_PREFIX);
                    let term = format!("{name} > {placeholder}");
                    // The caller's own filter still holds: both have to, so the two are
                    // conjoined and the caller's is bracketed, which is what keeps an
                    // expression of its own that reads `a OR b` from widening the page.
                    selection.expression = Some(match selection.expression {
                        Some(stated) => format!("({stated}) AND {term}"),
                        None => term,
                    });
                    selection.names.insert(
                        name,
                        Json::String(versioned::LAST_CHANGED_AT_ATTRIBUTE.to_string()),
                    );
                    selection.values.insert(placeholder, json!({NUMBER: since}));
                }
                selection.carry(&mut input, FILTER_EXPRESSION_INPUT);
                carry_selection(&mut input, requested)?;
            }
            // Both write batches are one `BatchWriteItem` over the write requests the tables
            // the request names carry: a put request per item written, a delete request per
            // key removed. How many one such call may carry is the called service's own bound,
            // so a batch past it is refused by THAT service rather than here.
            Self::BatchPutItem | Self::BatchDeleteItem => {
                let mut request_items = JsonMap::new();
                for (name, stated) in batch_tables(requested, self)? {
                    let Json::Array(entries) = stated else {
                        return Err(
                            format!("{A_BATCH_TABLE_IS_A_LIST} {TABLES_MEMBER}.{name}.").into(),
                        );
                    };
                    if entries.is_empty() {
                        return Err(
                            format!("{A_BATCH_TABLE_IS_NOT_EMPTY} {TABLES_MEMBER}.{name}.").into(),
                        );
                    }
                    let writes: Vec<Json> = entries
                        .iter()
                        .map(|entry| match self {
                            Self::BatchDeleteItem => {
                                json!({DELETE_REQUEST_INPUT: {KEY_INPUT: entry}})
                            }
                            _ => json!({PUT_REQUEST_INPUT: {ITEM_INPUT: entry}}),
                        })
                        .collect();
                    request_items.insert(name, Json::Array(writes));
                }
                input.insert(REQUEST_ITEMS_INPUT.to_string(), Json::Object(request_items));
            }
            // The read batch is one `BatchGetItem` over the keys each table the request names
            // states, with that table's own read flag and projection — and nothing else: a
            // batched read holds over no condition, so an entry stating one states an element
            // this operation does not take.
            Self::BatchGetItem => {
                let mut request_items = JsonMap::new();
                for (name, stated) in batch_tables(requested, self)? {
                    let keys = match stated.get(KEYS_MEMBER) {
                        Some(Json::Array(keys)) if !keys.is_empty() => keys.clone(),
                        _ => return Err(value_not_found(&[TABLES_MEMBER, &name, KEYS_MEMBER]).into()),
                    };
                    if stated.get(CONDITION_MEMBER).is_some() {
                        return Err(unsupported_element(&[CONDITION_MEMBER]).into());
                    }
                    let mut per_table = JsonMap::new();
                    per_table.insert(KEYS_INPUT.to_string(), Json::Array(keys));
                    carry_bool(
                        &mut per_table,
                        &stated,
                        CONSISTENT_READ_MEMBER,
                        CONSISTENT_READ_INPUT,
                    )?;
                    held_expression(&stated, PROJECTION_MEMBER)?
                        .carry(&mut per_table, PROJECTION_EXPRESSION_INPUT);
                    request_items.insert(name, Json::Object(per_table));
                }
                input.insert(REQUEST_ITEMS_INPUT.to_string(), Json::Object(request_items));
            }
            // A TRANSACTION carries the actions its own `transactItems` states, each against
            // the table that entry names ([`transact`]).
            Self::TransactGetItems => {
                return Ok(wire_values(&transact::get_request(requested)?))
            }
            Self::TransactWriteItems => {
                return Ok(wire_values(&transact::write_request(requested)?))
            }
        }
        Ok(wire_values(&Json::Object(input)))
    }

    /// The result the step's response half is handed, read out of what DynamoDB answered.
    ///
    /// A single-item operation answers the ITEM — the one it read, the one it wrote, or the one
    /// it removed — and a selection answers the page it read: its items, the token that
    /// continues it and how many values it examined. `null` is the result of a read that found
    /// no item, which is what a field whose item is not there resolves to.
    ///
    /// A delta SYNC answers the page it read too, and the moment that sync STARTED beside it,
    /// which is stamped on by [`answered`] because it is read BEFORE the page.
    ///
    /// `requested` is the resolver's own request object and `built` the DynamoDB input made
    /// from it: what a call that answers no values of its own came to is read off the one it
    /// carried — the item a put wrote, the keys a transaction addressed — rather than off the
    /// answer.
    fn read_answer(self, requested: &Json, built: &Json, answered: &Json) -> Json {
        match self {
            Self::GetItem => plain_member(answered, ITEM_OUTPUT),
            // What a put came to is the item it wrote, which the request itself describes: the
            // call is answered the values it REPLACED, and the item now in the table is the
            // one it carried.
            Self::PutItem => built.get(ITEM_INPUT).map_or(Json::Null, plain_value),
            Self::UpdateItem | Self::DeleteItem => plain_member(answered, ATTRIBUTES_OUTPUT),
            Self::Query | Self::Scan => {
                let mut page = read_page(answered);
                page.insert(
                    SCANNED_COUNT_MEMBER.to_string(),
                    answered
                        .get(SCANNED_COUNT_OUTPUT)
                        .cloned()
                        .unwrap_or_else(|| json!(0)),
                );
                Json::Object(page)
            }
            Self::Sync => Json::Object(read_page(answered)),
            // What a write batch came to is what it wrote or removed, per table, which the
            // request itself describes: `BatchWriteItem` answers only what it did NOT carry
            // out, which is reported beside it under the member that batch states it in.
            Self::BatchPutItem => batch_answer(
                built,
                answered,
                |write| write.get(PUT_REQUEST_INPUT).and_then(|put| put.get(ITEM_INPUT)),
                UNPROCESSED_ITEMS_MEMBER,
            ),
            Self::BatchDeleteItem => batch_answer(
                built,
                answered,
                |write| {
                    write
                        .get(DELETE_REQUEST_INPUT)
                        .and_then(|delete| delete.get(KEY_INPUT))
                },
                UNPROCESSED_KEYS_MEMBER,
            ),
            // What a read batch came to is ONE SLOT PER KEY IT ASKED FOR, per table, beside
            // the keys it did not get to ([`read_batch_answer`]).
            Self::BatchGetItem => read_batch_answer(built, answered),
            // What a TRANSACTION came to is one slot per entry its request stated: the item
            // each entry of a read answered, and the keys the entries of a write addressed
            // ([`transact`]).
            Self::TransactGetItems => transact::get_result(answered),
            Self::TransactWriteItems => transact::write_result(requested),
        }
    }
}

/// The page every selection answers, read out of what the call answered: the items it read,
/// unmarshalled, and the token that continues the selection where it left off — `null` where
/// the call read the selection to its end.
///
/// The one reading of a page, so a `Query`, a `Scan` and a delta `Sync` report the items they
/// read and the cursor that continues them the same way.
fn read_page(answered: &Json) -> JsonMap<String, Json> {
    let items: Vec<Json> = answered
        .get(ITEMS_OUTPUT)
        .and_then(Json::as_array)
        .map(|items| items.iter().map(plain_value).collect())
        .unwrap_or_default();
    let mut page = JsonMap::new();
    page.insert(ITEMS_MEMBER.to_string(), Json::Array(items));
    page.insert(
        NEXT_TOKEN_MEMBER.to_string(),
        answered
            .get(LAST_EVALUATED_KEY_OUTPUT)
            .filter(|key| key.is_object())
            .cloned()
            .unwrap_or(Json::Null),
    );
    page
}

/// Replace the key a page stopped at with the TOKEN that continues the selection from it: an id
/// minted for that key and kept beside it ([`crate::state::resolver_pages`]), which carries
/// nothing of the key itself — not the stored key values, and not the attributes they are held
/// under.
fn continued(context: &PlaneContext, result: &mut Json) {
    let Some(page) = result.as_object_mut() else {
        return;
    };
    let Some(key) = page
        .get(NEXT_TOKEN_MEMBER)
        .filter(|stopped| stopped.is_object())
        .cloned()
    else {
        return;
    };
    let token = {
        let mut store = context.state.lock();
        store.resolver_pages.mint(&key)
    };
    page.insert(NEXT_TOKEN_MEMBER.to_string(), Json::String(token));
}

/// The request object a selection is built from, with the token it resumes from REPLACED by the
/// key that token stands for — or the refusal for a token this endpoint cannot resume from.
///
/// A selection naming no token starts at the beginning and is built from the request as it
/// stands. One naming a token resumes from the key this endpoint minted that token for: a value
/// it did not mint, or no longer holds, continues nothing, so the selection is refused rather
/// than silently read from the beginning again.
fn resuming(context: &PlaneContext, requested: &Json) -> Result<Option<Json>, Refused> {
    let token = match requested.get(NEXT_TOKEN_MEMBER) {
        None | Some(Json::Null) => return Ok(None),
        Some(Json::String(token)) => token.clone(),
        Some(_) => return Err(Refused::not_a_pagination_token()),
    };
    let stopped = {
        let store = context.state.lock();
        store.resolver_pages.resumed(&token).cloned()
    };
    let stopped = stopped.ok_or_else(Refused::not_a_pagination_token)?;
    let mut resumed = requested.clone();
    if let Some(members) = resumed.as_object_mut() {
        members.insert(
            NEXT_TOKEN_MEMBER.to_string(),
            Json::String(encoded_token(&stopped)),
        );
    }
    Ok(Some(resumed))
}

/// The moment a delta sync is to report the changes made AFTER, in epoch milliseconds, or
/// `None` for a request that states none — the sync of a client that holds nothing yet, which
/// is answered the whole table.
///
/// "`lastSync`" is that moment as the caller last read it off a sync's own `startedAt`, so a
/// value that is no whole number of milliseconds is refused by its member rather than read as
/// no moment at all — a moment carried as a fractional number is that same whole moment where
/// it has no fraction, which is the form a field typed as a timestamp renders it in. A moment at
/// or before the epoch is no claim about what the caller holds, and is the same whole-table sync.
fn changed_since(requested: &Json) -> Result<Option<i64>, String> {
    let held = match requested.get(LAST_SYNC_MEMBER) {
        None | Some(Json::Null) => return Ok(None),
        Some(held) => held,
    };
    let since = held
        .as_i64()
        .or_else(|| {
            held.as_f64()
                .filter(|moment| moment.fract() == 0.0)
                .map(|moment| moment as i64)
        })
        .ok_or_else(|| format!("{A_COUNT_IS_A_NUMBER} {LAST_SYNC_MEMBER}."))?;
    Ok(Some(since).filter(|since| *since > 0))
}

/// The result of one READ batch: for every table the request named, the item answered for each
/// of the keys it asked for — in the request's own order, `null` at a key the table answered
/// none for — beside the keys the call did not get to.
///
/// The slots are built by mapping over the REQUESTED keys rather than over the items answered,
/// because `BatchGetItem` "returns the attributes of one or more items" and answers nothing at
/// all for a key it found no item for: a list built from the answer alone is shorter than the
/// key list it stands for, so every position after the first absent key would be attributed to
/// the wrong key. A table's own entry is a list of exactly as many slots as that table's
/// `keys`, which is what lets a resolver correlate `data[<table>][i]` with `keys[i]` and append
/// a per-key error for each hole.
///
/// `unprocessedKeys` is stated for every table the request named too — the empty list where the
/// call got to all of that table's keys — so a resolver reads one entry per table it asked
/// about either way.
fn read_batch_answer(requested: &Json, answered: &Json) -> Json {
    let requested_tables = requested
        .get(REQUEST_ITEMS_INPUT)
        .and_then(Json::as_object);
    let answered_items = answered.get(RESPONSES_OUTPUT).and_then(Json::as_object);
    let keys_left = answered
        .get(UNPROCESSED_KEYS_OUTPUT)
        .and_then(Json::as_object);
    let mut data = JsonMap::new();
    let mut unprocessed = JsonMap::new();
    for (name, stated) in requested_tables.into_iter().flatten() {
        let no_keys: Vec<Json> = Vec::new();
        let asked = stated
            .get(KEYS_INPUT)
            .and_then(Json::as_array)
            .unwrap_or(&no_keys);
        let read = answered_items
            .and_then(|tables| tables.get(name))
            .and_then(Json::as_array)
            .unwrap_or(&no_keys);
        data.insert(
            name.clone(),
            Json::Array(asked.iter().map(|key| answered_for(read, key)).collect()),
        );
        let left: Vec<Json> = keys_left
            .and_then(|tables| tables.get(name))
            .and_then(|stated| stated.get(KEYS_INPUT))
            .and_then(Json::as_array)
            .map(|keys| keys.iter().map(plain_value).collect())
            .unwrap_or_default();
        unprocessed.insert(name.clone(), Json::Array(left));
    }
    json!({
        DATA_MEMBER: Json::Object(data),
        UNPROCESSED_KEYS_MEMBER: Json::Object(unprocessed),
    })
}

/// The item `read` holds for `key`, unmarshalled, or `null` where the table answered none for
/// it.
///
/// A key is matched by the attributes it NAMES, because an item a table answers carries its
/// own non-key attributes beside them; the values are compared as DynamoDB holds them, which
/// is the form both the request's keys and the answer's items are in at this point.
fn answered_for(read: &[Json], key: &Json) -> Json {
    let Some(named) = key.as_object() else {
        return Json::Null;
    };
    read.iter()
        .find(|item| {
            named
                .iter()
                .all(|(attribute, value)| item.get(attribute) == Some(value))
        })
        .map_or(Json::Null, plain_value)
}

/// What a BATCH call REFUSED AS A WHOLE reports, which is the step's own `ctx.result` while its
/// response half runs over the failure: one slot per item it addressed, per table, and every one
/// of those items reported as one the call did NOT carry out — or `None` for a call that is no
/// batch, which reports no such value.
///
/// A batch that was refused before any of its tables was read or written got to NONE of the
/// items it named, and that is exactly what `unprocessedKeys` and `unprocessedItems` state: the
/// keys and the items left for the caller to retry. So a resolver reads such a refusal the same
/// way it reads a call that got to only some of them — one entry per table it asked about, with
/// the slots of `data` empty — rather than having to tell a refused call from a partial one.
///
/// Read off the CALL that was built ([`Call::wire_request`]), because that is where every table
/// the request named carries the keys and the items it addressed.
fn batch_refusal_result(call: Call, body: &Json) -> Option<Json> {
    if !call.is_batch() {
        return None;
    }
    let addressed = |entry: &Json| match call {
        Call::BatchDeleteItem => entry
            .get(DELETE_REQUEST_INPUT)
            .and_then(|delete| delete.get(KEY_INPUT))
            .map(plain_value),
        Call::BatchPutItem => entry
            .get(PUT_REQUEST_INPUT)
            .and_then(|put| put.get(ITEM_INPUT))
            .map(plain_value),
        _ => Some(plain_value(entry)),
    };
    let mut data = JsonMap::new();
    let mut left = JsonMap::new();
    for (name, stated) in body
        .get(REQUEST_ITEMS_INPUT)
        .and_then(Json::as_object)
        .into_iter()
        .flatten()
    {
        // A read batch states the keys of one table under that table's own `Keys`; a write
        // batch states the writes themselves as the table's list.
        let entries = match call {
            Call::BatchGetItem => stated.get(KEYS_INPUT).and_then(Json::as_array),
            _ => stated.as_array(),
        };
        let addressed: Vec<Json> = entries
            .into_iter()
            .flatten()
            .filter_map(addressed)
            .collect();
        data.insert(
            name.clone(),
            Json::Array(addressed.iter().map(|_| Json::Null).collect()),
        );
        left.insert(name.clone(), Json::Array(addressed));
    }
    let unprocessed = match call {
        Call::BatchPutItem => UNPROCESSED_ITEMS_MEMBER,
        _ => UNPROCESSED_KEYS_MEMBER,
    };
    Some(json!({
        DATA_MEMBER: Json::Object(data),
        unprocessed: Json::Object(left),
    }))
}

/// The result of one WRITE batch: what it carried per table, read back out of the call it
/// made with `written`, beside the writes DynamoDB did not carry out.
///
/// `written` is what one entry of a table's write list states — the item a put carries or the
/// key a delete addresses — so one reading serves both batches, and the unprocessed writes the
/// answer reports are read the same way.
fn batch_answer(
    requested: &Json,
    answered: &Json,
    written: impl Fn(&Json) -> Option<&Json> + Copy,
    unprocessed_member: &str,
) -> Json {
    let carried = |writes: &Json| -> Vec<Json> {
        writes
            .as_array()
            .map(|writes| writes.iter().filter_map(written).map(plain_value).collect())
            .unwrap_or_default()
    };
    let mut result = JsonMap::new();
    result.insert(
        DATA_MEMBER.to_string(),
        per_table(requested.get(REQUEST_ITEMS_INPUT), carried),
    );
    result.insert(
        unprocessed_member.to_string(),
        left_per_table(
            requested.get(REQUEST_ITEMS_INPUT),
            answered.get(UNPROCESSED_ITEMS_OUTPUT),
            carried,
        ),
    );
    Json::Object(result)
}

/// What a write batch did NOT carry out, reported for EVERY table the request addressed: that
/// table's own unprocessed writes, and the empty list where the call got to all of them.
///
/// One entry per table named, as the read batch reports its own unprocessed keys
/// ([`read_batch_answer`]): a resolver retries by walking the tables it asked about, so a table
/// the call finished has to be an empty list there rather than a missing entry — a map holding
/// no entry at all says nothing about which table has work left.
fn left_per_table(
    requested: Option<&Json>,
    left: Option<&Json>,
    read: impl Fn(&Json) -> Vec<Json>,
) -> Json {
    let left = left.and_then(Json::as_object);
    let tables = requested
        .and_then(Json::as_object)
        .map(|tables| {
            tables
                .iter()
                .map(|(name, _)| {
                    let writes = left
                        .and_then(|tables| tables.get(name))
                        .map(&read)
                        .unwrap_or_default();
                    (name.clone(), Json::Array(writes))
                })
                .collect::<JsonMap<String, Json>>()
        })
        .unwrap_or_default();
    Json::Object(tables)
}

/// One per-table map of a batch's result: every table the map `stated` names, with `read`
/// applied to that table's own entry.
///
/// An absent map is an empty one — a batch that left nothing unprocessed states no table —
/// so what a resolver reads is a map it can walk either way.
fn per_table(stated: Option<&Json>, read: impl Fn(&Json) -> Vec<Json>) -> Json {
    let tables = stated
        .and_then(Json::as_object)
        .map(|tables| {
            tables
                .iter()
                .map(|(name, entry)| (name.clone(), Json::Array(read(entry))))
                .collect::<JsonMap<String, Json>>()
        })
        .unwrap_or_default();
    Json::Object(tables)
}

/// The tables a BATCH request names and what it states for each, in the order the request
/// writes them, or the sentence the request is refused with.
///
/// "`tables`: the tables to … in" is where every batch operation of this data source states
/// what it addresses, so a request that names none addresses no table and is refused before
/// any call is built.
fn batch_tables(requested: &Json, call: Call) -> Result<Vec<(String, Json)>, Refused> {
    match requested.get(TABLES_MEMBER) {
        Some(Json::Object(tables)) if tables.len() > MAX_BATCH_TABLES => {
            Err(too_many_elements(REQUEST_ITEMS_INPUT, MAX_BATCH_TABLES))
        }
        Some(Json::Object(tables)) if !tables.is_empty() => Ok(tables
            .iter()
            .map(|(name, stated)| (name.clone(), stated.clone()))
            .collect()),
        Some(Json::Object(_)) => Err(requires_at_least_one_table(call.named_as()).into()),
        None | Some(Json::Null) => Err(requires_tables(call.named_as()).into()),
        Some(_) => Err(format!("{A_MEMBER_IS_A_MAP} {TABLES_MEMBER}.").into()),
    }
}

/// The item a `PutItem` request writes: the key it addresses and the values it carries, which
/// is one map.
///
/// The KEY is what such a request has to state — it is the one item the write addresses — and
/// the values beside it are optional, so a request carrying a key alone writes the item that
/// key is.
fn written_item(requested: &Json, operation: &str) -> Result<Json, String> {
    let mut item = JsonMap::new();
    for member in [KEY_MEMBER, ATTRIBUTE_VALUES_MEMBER] {
        match requested.get(member) {
            None | Some(Json::Null) => {}
            Some(Json::Object(members)) => {
                item.extend(members.iter().map(|(name, value)| (name.clone(), value.clone())));
            }
            Some(_) => return Err(format!("{A_MEMBER_IS_A_MAP} {member}.")),
        }
    }
    if requested
        .get(KEY_MEMBER)
        .and_then(Json::as_object)
        .is_none_or(JsonMap::is_empty)
    {
        return Err(requires_a_key(operation));
    }
    Ok(Json::Object(item))
}

/// Every attribute value of a built call as DynamoDB's own WIRE form carries it.
///
/// Two types are written differently by the representation a resolver's request object carries
/// and by the one the service's input takes, and each is converted wherever it appears in the
/// call — at the top of an item, inside a map, inside a list, in a key, in a set and among the
/// values an expression is parameterised with:
///
/// * the NUMBER, which a request object carries as the JSON number it is
///   (`$util.dynamodb.toDynamoDB(3)` is `{"N": 3}`) while the wire form carries every number as
///   text;
/// * the NULL, which a request object marks with no content at all
///   (`$util.dynamodb.toDynamoDB(null)` is `{"NULL": null}`) while the wire form states the
///   marker itself (`AttributeValue$NULL` is a boolean), so an attribute value carrying
///   nothing is one the service reads as naming no type at all.
///
/// Nothing else of the call is touched.
fn wire_values(value: &Json) -> Json {
    match value {
        Json::Object(members) => Json::Object(
            members
                .iter()
                .map(|(name, held)| {
                    let written = match (name.as_str(), held) {
                        (NUMBER, Json::Number(count)) => Json::String(count.to_string()),
                        (NULL, Json::Null) => Json::Bool(true),
                        (NUMBER_SET, Json::Array(elements)) => Json::Array(
                            elements
                                .iter()
                                .map(|element| match element {
                                    Json::Number(count) => Json::String(count.to_string()),
                                    other => other.clone(),
                                })
                                .collect(),
                        ),
                        (_, held) => wire_values(held),
                    };
                    (name.clone(), written)
                })
                .collect(),
        ),
        Json::Array(elements) => Json::Array(elements.iter().map(wire_values).collect()),
        other => other.clone(),
    }
}

/// The members every selection of a page carries, where the request states them: which index
/// it reads, how many values it reads, whether the read is consistent, which attributes it
/// projects, what it selects and where the previous page left off.
fn carry_selection(input: &mut JsonMap<String, Json>, requested: &Json) -> Result<(), Refused> {
    if let Some(index) = requested.get(INDEX_MEMBER).and_then(Json::as_str) {
        input.insert(INDEX_NAME_INPUT.to_string(), Json::String(index.to_string()));
    }
    carry_number(input, requested, LIMIT_MEMBER, LIMIT_INPUT)?;
    carry_bool(input, requested, CONSISTENT_READ_MEMBER, CONSISTENT_READ_INPUT)?;
    if let Some(select) = requested.get(SELECT_MEMBER).and_then(Json::as_str) {
        input.insert(SELECT_INPUT.to_string(), Json::String(select.to_string()));
    }
    expression(requested, PROJECTION_MEMBER)?.carry(input, PROJECTION_EXPRESSION_INPUT);
    match requested.get(NEXT_TOKEN_MEMBER) {
        None | Some(Json::Null) => {}
        Some(Json::String(token)) => {
            let key = decoded_token(token).ok_or_else(Refused::not_a_pagination_token)?;
            input.insert(EXCLUSIVE_START_KEY_INPUT.to_string(), key);
        }
        Some(_) => return Err(Refused::not_a_pagination_token()),
    }
    Ok(())
}

/// One `{expression, expressionNames, expressionValues}` object of a request, read as the
/// three members DynamoDB's own input carries them in.
#[derive(Debug, Clone, Default)]
struct Expression {
    expression: Option<String>,
    names: JsonMap<String, Json>,
    values: JsonMap<String, Json>,
}

impl Expression {
    /// Carry this expression into `input` under `member` — the name DynamoDB's input gives
    /// this expression — with its names and values MERGED into the request's own maps, because
    /// one call carries one map of each however many of its expressions contribute to them.
    fn carry(self, input: &mut JsonMap<String, Json>, member: &str) {
        let Some(expression) = self.expression else {
            return;
        };
        input.insert(member.to_string(), Json::String(expression));
        merged(input, EXPRESSION_NAMES_INPUT, self.names);
        merged(input, EXPRESSION_VALUES_INPUT, self.values);
    }
}

/// Add `contributed` to the map `member` of `input`, which one more expression of the same
/// request contributes to.
fn merged(input: &mut JsonMap<String, Json>, member: &str, contributed: JsonMap<String, Json>) {
    if contributed.is_empty() {
        return;
    }
    let mut held = match input.remove(member) {
        Some(Json::Object(held)) => held,
        _ => JsonMap::new(),
    };
    held.extend(contributed);
    input.insert(member.to_string(), Json::Object(held));
}

/// The expression object `member` of `requested` carries, or the sentence it is refused with.
/// A member the request does not state contributes nothing.
///
/// Every value such an object parameterises its expression by is an ATTRIBUTE VALUE — the one
/// representation DynamoDB holds a value in — so a placeholder carrying a plain value instead
/// is refused by the placeholder it was stated at rather than sent as a value the call cannot
/// carry.
fn expression(requested: &Json, member: &str) -> Result<Expression, String> {
    let held = match requested.get(member) {
        None | Some(Json::Null) => return Ok(Expression::default()),
        Some(Json::Object(members)) => members,
        Some(_) => return Err(format!("{A_MEMBER_IS_A_MAP} {member}.")),
    };
    let map = |name: &str| -> Result<JsonMap<String, Json>, String> {
        match held.get(name) {
            None | Some(Json::Null) => Ok(JsonMap::new()),
            Some(Json::Object(members)) => Ok(members.clone()),
            Some(_) => Err(format!("{A_MEMBER_IS_A_MAP} {member}.{name}.")),
        }
    };
    let expression = match held.get(EXPRESSION_MEMBER) {
        None | Some(Json::Null) => None,
        Some(Json::String(text)) => Some(text.clone()),
        Some(_) => return Err(format!("{AN_EXPRESSION_IS_TEXT} {member}.{EXPRESSION_MEMBER}.")),
    };
    let values = map(EXPRESSION_VALUES_MEMBER)?;
    for (placeholder, value) in &values {
        if !value.is_object() {
            return Err(expected_an_object(
                &[member, EXPRESSION_VALUES_MEMBER, placeholder],
                value,
            ));
        }
    }
    Ok(Expression {
        expression,
        names: map(EXPRESSION_NAMES_MEMBER)?,
        values,
    })
}

/// The same expression object, where a member the request STATED has to state the expression it
/// holds over: a `projection`, a `filter` or a `condition` carrying none holds over nothing, so
/// the request is refused rather than read as one stating no predicate at all — which would
/// read, write or report more than the resolver asked for. The refusal names the BLOCK that is
/// incomplete ([`requires_an_expression`]).
///
/// A `condition` of a write through a VERSIONED data source states the attributes a comparison
/// leaves out and the consistency it is read at instead of an expression
/// ([`conditional::absorbed`]), which is a condition about the item's own version rather than a
/// predicate: a condition carrying one of those members states something, and is read as it
/// stands.
fn held_expression(requested: &Json, member: &str) -> Result<Expression, String> {
    let read = expression(requested, member)?;
    let stated_at_all = stated(requested, member).is_some();
    let holds_otherwise = CONDITION_WITHOUT_AN_EXPRESSION.iter().any(|beside| {
        requested
            .get(member)
            .and_then(|held| held.get(*beside))
            .is_some_and(|held| !held.is_null())
    });
    if read.expression.is_none() && stated_at_all && !holds_otherwise {
        return Err(requires_an_expression(member));
    }
    Ok(read)
}

/// The members a `condition` may state INSTEAD of an expression, which are the ones a write of
/// a versioned data source holds its own comparison over ([`conditional`]).
const CONDITION_WITHOUT_AN_EXPRESSION: &[&str] =
    &["equalsIgnore", CONSISTENT_READ_MEMBER, "conflictHandler"];

/// What `member` of `requested` states, or `None` for a member it does not state at all — a
/// member stated as `null` among them.
fn stated<'a>(requested: &'a Json, member: &str) -> Option<&'a Json> {
    requested.get(member).filter(|held| !held.is_null())
}

/// The key one operation addresses, as the call's own input carries it, or the sentence a
/// request addressing no item is refused with.
fn addressed_key(requested: &Json, call: Call) -> Result<Json, String> {
    match requested.get(KEY_MEMBER) {
        Some(Json::Object(members)) if !members.is_empty() => Ok(Json::Object(members.clone())),
        Some(Json::Object(_)) | None | Some(Json::Null) => Err(requires_a_key(call.named_as())),
        Some(_) => Err(format!("{A_MEMBER_IS_A_MAP} {KEY_MEMBER}.")),
    }
}

/// The object `member` of `requested` carries, which an operation addressing one item needs.
fn object(requested: &Json, member: &str) -> Result<Json, String> {
    match requested.get(member) {
        Some(Json::Object(members)) if !members.is_empty() => Ok(Json::Object(members.clone())),
        Some(Json::Object(_)) | None | Some(Json::Null) => {
            Err(value_not_found(&[member]))
        }
        Some(_) => Err(format!("{A_MEMBER_IS_A_MAP} {member}.")),
    }
}

/// Carry a boolean member of the request into `input` where it states one.
///
/// A member of another shape is no boolean, and the call is refused by that member's name
/// rather than made without what the request asked for.
fn carry_bool(
    input: &mut JsonMap<String, Json>,
    requested: &Json,
    member: &str,
    name: &str,
) -> Result<(), String> {
    match requested.get(member) {
        None | Some(Json::Null) => Ok(()),
        Some(Json::Bool(decided)) => {
            input.insert(name.to_string(), Json::Bool(*decided));
            Ok(())
        }
        Some(_) => Err(format!("{A_FLAG_IS_A_BOOLEAN} {member}.")),
    }
}

/// Carry a numeric member of the request into `input` where it states one, under the same
/// reading: a member of another shape is no count, so the call is refused by its name.
fn carry_number(
    input: &mut JsonMap<String, Json>,
    requested: &Json,
    member: &str,
    name: &str,
) -> Result<(), String> {
    match requested.get(member) {
        None | Some(Json::Null) => Ok(()),
        Some(held) => {
            let count = held
                .as_i64()
                .ok_or_else(|| format!("{A_COUNT_IS_A_NUMBER} {member}."))?;
            input.insert(name.to_string(), json!(count));
            Ok(())
        }
    }
}

/// The member `name` of what DynamoDB answered, unmarshalled — `null` where the answer
/// carries none, which is how DynamoDB reports that there was no such item.
fn plain_member(answered: &Json, name: &str) -> Json {
    answered
        .get(name)
        .filter(|held| !held.is_null())
        .map_or(Json::Null, plain_value)
}

/// One DynamoDB attribute value as the PLAIN JSON value it holds, which is what a resolver's
/// response half reads.
///
/// The inverse of the marshalling a request object is written with
/// (`$util.dynamodb.toDynamoDB` and its typed siblings): a one-member object naming an
/// attribute type carries that type's content, a list and a map are unmarshalled through
/// this, and a value that is no attribute value at all stands for itself.
#[must_use]
pub fn plain_value(value: &Json) -> Json {
    let Some(members) = value.as_object() else {
        return value.clone();
    };
    let mut named = members.iter();
    let (Some((kind, content)), None) = (named.next(), named.next()) else {
        // Not one attribute value but a MAP of them, which is what an item is: every member
        // carries its own attribute value.
        return Json::Object(
            members
                .iter()
                .map(|(name, held)| (name.clone(), plain_value(held)))
                .collect(),
        );
    };
    match (kind.as_str(), content) {
        (STRING | BINARY, Json::String(text)) => Json::String(text.clone()),
        (NUMBER, held) => number(held),
        (BOOLEAN, Json::Bool(decided)) => Json::Bool(*decided),
        (NULL, _) => Json::Null,
        (LIST, Json::Array(elements)) => {
            Json::Array(elements.iter().map(plain_value).collect())
        }
        (MAP, Json::Object(nested)) => Json::Object(
            nested
                .iter()
                .map(|(name, held)| (name.clone(), plain_value(held)))
                .collect(),
        ),
        (NUMBER_SET, Json::Array(elements)) => {
            Json::Array(elements.iter().map(number).collect())
        }
        (STRING_SET | BINARY_SET, Json::Array(elements)) => Json::Array(elements.clone()),
        // A one-member object that is not an attribute value is a map holding one member.
        _ => Json::Object(
            [(kind.clone(), plain_value(content))]
                .into_iter()
                .collect(),
        ),
    }
}

/// A number attribute's content as the JSON number it holds: DynamoDB carries every number as
/// TEXT, so the text is read back as the number it stands for and a value that is already a
/// number stands for itself.
fn number(content: &Json) -> Json {
    match content {
        Json::String(text) => ::serde_json::from_str::<Json>(text.trim())
            .ok()
            .filter(Json::is_number)
            .unwrap_or_else(|| Json::String(text.clone())),
        other => other.clone(),
    }
}

/// The token a selection reports for the page AFTER the one it read: the key DynamoDB answered
/// as the last one it evaluated, held as base64url text so a client carries it back opaquely.
fn encoded_token(key: &Json) -> String {
    use ::base64::Engine as _;
    ::base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(key.to_string())
}

/// The key one such token stands for, or `None` for text that is not a token this endpoint
/// issued.
fn decoded_token(token: &str) -> Option<Json> {
    use ::base64::Engine as _;
    let decoded = ::base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(token.trim())
        .ok()?;
    let parsed: Json = ::serde_json::from_slice(&decoded).ok()?;
    parsed.is_object().then_some(parsed)
}

/// Make the call `target` names against Amazon DynamoDB in `region`, in process, and answer
/// the document it answered with.
///
/// The hop is the emulator's own in-process transport, signed for the called service by the
/// tree's one in-process signer with the credential this endpoint holds — which is never
/// reported or logged — so the call is served by the DynamoDB this emulator mounts and no
/// connection is opened. A refusal that service ANSWERED is read off the answer and reported
/// as that service's own error class; an answer from no service at all (an emulator with no
/// DynamoDB mounted) is reported as a call that could not be made.
async fn called(
    context: &PlaneContext,
    region: &str,
    target: &str,
    body: &Json,
) -> Result<Json, Refused> {
    let host = format!("{ARN_SERVICE}.{region}.amazonaws.com");
    let mut request = ::http::Request::builder()
        .method(::http::Method::POST)
        .uri(format!("https://{host}/"))
        .header(::http::header::HOST, host.clone())
        .header(::http::header::CONTENT_TYPE, WIRE_MEDIA_TYPE)
        .header(WIRE_TARGET_FIELD, format!("{WIRE_TARGET_PREFIX}{target}"))
        .body(body.to_string().into_bytes())
        .map_err(|error| Refused::unmade(&format!("{NOT_CALLED} {error}")))?;
    ::service_common::in_process_sigv4::sign_callback_request(
        &mut request,
        ARN_SERVICE,
        region,
        &context.callback,
    )
    .await
    .map_err(|error| Refused::unmade(&format!("{NOT_SIGNED} {error}")))?;
    let (parts, payload) = request.into_parts();
    let request = ::aws_smithy_runtime_api::http::Request::try_from(::http::Request::from_parts(
        parts,
        ::aws_smithy_types::body::SdkBody::from(::bytes::Bytes::from(payload)),
    ))
    .map_err(|error| Refused::unmade(&format!("{NOT_CALLED} {error}")))?;
    let answer = ::aws_smithy_runtime_api::client::http::HttpConnector::call(
        &context.callback.http_connector(),
        request,
    )
    .await
    .map_err(|error| {
        Refused::unmade(&format!(
            "{NOT_CALLED} {}",
            ::aws_smithy_types::error::display::DisplayErrorContext(&error)
        ))
    })?;
    let status = answer.status().as_u16();
    // The identifier of the ANSWER, read off that answer rather than minted beside it: the id a
    // relayed message names the call by is the one the called service reported for it, so a
    // client correlating the two reads one identifier, in the form that service spells its ids in
    // ([`::service_common::relayed_refusal::answered_request_id`]).
    let request_id = ::service_common::relayed_refusal::answered_request_id(answer.headers());
    let payload = answer.body().bytes().unwrap_or_default().to_vec();
    if ::service_common::in_process_refusal::is_transport_refusal(&payload) {
        return Err(Refused::unmade(NO_SUCH_SERVICE));
    }
    let document: Json = ::serde_json::from_slice(&payload).unwrap_or(Json::Null);
    if status == SERVED_STATUS {
        return Ok(document);
    }
    // What the OWNING service answered about the call, which is what a client of this field
    // has to act on: the error class and the sentence DynamoDB stated, inside the envelope the
    // SDK layer that relayed the call states around a failed one — which service answered,
    // with what status, under which request id and after how many attempts
    // ([`::service_common::relayed_refusal`]). A client recovers the status and the service
    // from that envelope, so a relayed sentence carries it exactly as AWS's own does.
    Err(Refused {
        message: format!(
            "{}{}",
            answered_message(&document),
            ::service_common::relayed_refusal::relay_envelope_of(
                ::service_common::relayed_refusal::RelayedCall::once(RELAYED_SERVICE, status),
                &request_id,
            )
        ),
        error_type: answered_error_type(&answered_code(&document)),
        data: None,
        document: Some(Box::new(document)),
    })
}

/// The error class the called service answered under, read off the type its refusal names
/// (`com.amazonaws.dynamodb#ConditionalCheckFailedException`), whose last segment is the class
/// itself.
fn answered_code(document: &Json) -> String {
    document
        .get(ERROR_TYPE_MEMBER)
        .and_then(Json::as_str)
        .map(|named| {
            named
                .rsplit(['#', ':'])
                .next()
                .unwrap_or(named)
                .to_string()
        })
        .filter(|code| !code.is_empty())
        .unwrap_or_else(|| UNKNOWN_ERROR_CODE.to_string())
}

/// The sentence it answered with, under either spelling an AWS JSON refusal carries it in.
fn answered_message(document: &Json) -> String {
    [ERROR_MESSAGE_MEMBER, ERROR_MESSAGE_MEMBER_CAPITALISED]
        .iter()
        .filter_map(|member| document.get(*member).and_then(Json::as_str))
        .next()
        .unwrap_or(NOT_ANSWERED)
        .to_string()
}

/// Why one call did not produce a result: the sentence it did not resolve with, and the type
/// the step's own `ctx.error.type` carries.
#[derive(Debug, Clone)]
pub struct Refused {
    /// The sentence the step did not resolve with.
    pub message: String,
    /// The class of the refusal, as an error of the field reports it as its `errorType`.
    pub error_type: String,
    /// What the refusal carries BESIDE its sentence, where the refusal is one AppSync reports a
    /// value with: the row as the server holds it, which is what the error of an unresolved
    /// conflict carries so the caller can build the write it retries with
    /// ([`versioned::written`]), and the reasons a CANCELLED transaction was cancelled for
    /// ([`transact::cancelled`]). `None` for every refusal that reports no value of its own.
    ///
    /// BOXED, with the document below: a refusal travels as the `Err` of every reading of a
    /// call, so what it costs to carry one is paid by every one of those results.
    pub data: Option<Box<Json>>,
    /// The refusal DOCUMENT the called service answered, where it answered one: a reading of
    /// the call needing more of that refusal than its sentence — the per-entry reasons a
    /// CANCELLED transaction carries ([`transact::cancelled`]) — reads it off this rather than
    /// out of the message. `None` for a refusal no service answered.
    pub document: Option<Box<Json>>,
}

impl Refused {
    /// A request this data source cannot act on: the step's own definition produced it, so it
    /// is an error of that CODE rather than anything the owning service answered.
    fn request(message: String) -> Self {
        Self {
            message,
            error_type: REQUEST_ERROR_TYPE.to_string(),
            data: None,
            document: None,
        }
    }

    /// A request carrying a pagination token this endpoint did not mint: the value is an
    /// ARGUMENT of the request the endpoint cannot read rather than a definition it cannot
    /// act on, so it is reported under the class AppSync words an illegal argument with
    /// ([`ILLEGAL_ARGUMENT_ERROR_TYPE`]), with the one fixed sentence it states for a token it
    /// cannot read and nothing of the value that was carried.
    fn not_a_pagination_token() -> Self {
        Self {
            message: crate::state::INVALID_PAGINATION_TOKEN_MESSAGE.to_string(),
            error_type: ILLEGAL_ARGUMENT_ERROR_TYPE.to_string(),
            data: None,
            document: None,
        }
    }

    /// A call that was never MADE: there is no answer from the owning service to report, so
    /// the step is reported as one whose call could not be placed, under the class a client
    /// raises for a call it could not complete.
    fn unmade(reason: &str) -> Self {
        Self {
            message: reason.to_string(),
            error_type: answered_error_type(BASE_EXCEPTION),
            data: None,
            document: None,
        }
    }
}

/// A sentence with no class of its own is a request this data source cannot act on
/// ([`Refused::request`]), which is what every member reading of a request object answers
/// with: the readings state the member to correct and leave the classification to this one
/// place.
impl From<String> for Refused {
    fn from(message: String) -> Self {
        Self::request(message)
    }
}

/// The `errorType` of what the OWNING service answered about the call: AppSync reports a
/// downstream refusal as the service it came from and the class of the exception its client
/// raised.
///
/// Which class that is follows the called service's own MODEL: an error DynamoDB declares for
/// one of these operations is raised as that error's own class, and anything else it answers
/// — an authorization refusal, a request it could not read, a fault of its frontend — is
/// raised as the service's BASE exception, because a client has no modelled class to raise for
/// it ([`MODELLED_ERRORS`]).
fn answered_error_type(code: &str) -> String {
    let class = if MODELLED_ERRORS.contains(&code) {
        code
    } else {
        BASE_EXCEPTION
    };
    format!("{ANSWERED_ERROR_TYPE_PREFIX}{class}")
}

/// The errors Amazon DynamoDB DECLARES for the operations an `AMAZON_DYNAMODB` data source
/// serves, each of which a client raises under its own name.
///
/// Source: the `errors` of `GetItem`, `PutItem`, `UpdateItem`, `DeleteItem`, `Query`, `Scan`,
/// `TransactGetItems` and `TransactWriteItems` in that service's model
/// (`smithy_query(query="operation",operation="GetItem,PutItem,UpdateItem,DeleteItem,Query,Scan,TransactGetItems,TransactWriteItems",
/// model_path="services/service-com-amazonaws-dynamodb-dynamodb-20120810/smithy-model/com-amazonaws-dynamodb-dynamodb-20120810.json")`).
const MODELLED_ERRORS: &[&str] = &[
    "ConditionalCheckFailedException",
    "IdempotentParameterMismatchException",
    "InternalServerError",
    "InvalidEndpointException",
    "ItemCollectionSizeLimitExceededException",
    "ProvisionedThroughputExceededException",
    "ReplicatedWriteConflictException",
    "RequestLimitExceeded",
    "ResourceNotFoundException",
    "ThrottlingException",
    "TransactionCanceledException",
    "TransactionConflictException",
    "TransactionInProgressException",
];

/// The class a client raises for an answer the called service's model declares no error for:
/// that service's own base exception.
const BASE_EXCEPTION: &str = "DynamoDbException";

/// The ARN namespace, the endpoint prefix and the signing name of the called service, which
/// are one value for Amazon DynamoDB, and the resource type a table's ARN carries.
const ARN_SERVICE: &str = "dynamodb";
const TABLE_RESOURCE_PREFIX: &str = "table/";

/// The namespace Amazon DynamoDB publishes its IAM actions under.
const ACTION_NAMESPACE: &str = "dynamodb";

/// The wire form the called service is reached by: its media type and the field naming the
/// operation, both the tree's own spellings of the `awsJson` protocol
/// (`service_common::response_media_type`, `service_common::rpc_target`), and the prefix that
/// field's value carries, which is the service shape's own name (`DynamoDB_20120810`,
/// `smithy_query(query="service_info")` of that service's model).
const WIRE_MEDIA_TYPE: &str = ::service_common::response_media_type::AWS_JSON_1_0;
const WIRE_TARGET_FIELD: &str = ::service_common::rpc_target::TARGET_HEADER;
const WIRE_TARGET_PREFIX: &str = "DynamoDB_20120810.";

/// The status that service answers a call it SERVED with; every other status carries a
/// refusal.
const SERVED_STATUS: u16 = 200;

/// The members of the request object this data source is handed.
const OPERATION_MEMBER: &str = "operation";
const KEY_MEMBER: &str = "key";
const UPDATE_MEMBER: &str = "update";
const CONDITION_MEMBER: &str = "condition";
const QUERY_MEMBER: &str = "query";
const FILTER_MEMBER: &str = "filter";
const PROJECTION_MEMBER: &str = "projection";
/// The three members an EXPRESSION document carries, which is both what this data source's
/// request object states a predicate in and what the `$util.transform` helper that builds one
/// answers ([`crate::service::graphql_api::mapping_template::transform`]): one reading of the
/// names, so the builder and the reader cannot disagree about one document.
pub(super) const EXPRESSION_MEMBER: &str = "expression";
/// See [`EXPRESSION_MEMBER`].
pub(super) const EXPRESSION_NAMES_MEMBER: &str = "expressionNames";
/// See [`EXPRESSION_MEMBER`].
pub(super) const EXPRESSION_VALUES_MEMBER: &str = "expressionValues";
const INDEX_MEMBER: &str = "index";
const LIMIT_MEMBER: &str = "limit";
const CONSISTENT_READ_MEMBER: &str = "consistentRead";
const SCAN_INDEX_FORWARD_MEMBER: &str = "scanIndexForward";
const SELECT_MEMBER: &str = "select";
const SEGMENT_MEMBER: &str = "segment";
const TOTAL_SEGMENTS_MEMBER: &str = "totalSegments";
const NEXT_TOKEN_MEMBER: &str = "nextToken";
/// The members a delta SYNC and a write through a VERSIONED data source state about the LOG of
/// changes beside the table: the partition a write logs its change under, whether the record it
/// appends carries the index attributes, the index a sync reads the log through, and the
/// partition it narrows the records to ([`delta_sync`]). One reading of each name, so the helper
/// module that BUILDS such a request and the module that reads it cannot disagree about one.
const CUSTOM_PARTITION_KEY_MEMBER: &str = "customPartitionKey";
const POPULATE_INDEX_FIELDS_MEMBER: &str = "populateIndexFields";
const DELTA_INDEX_NAME_MEMBER: &str = "deltaIndexName";
const BASE_PARTITION_KEY_MEMBER: &str = "basePartitionKey";
/// The members a delta SYNC states and reports: the moment the caller last synced at, and the
/// moment this sync started — both in epoch milliseconds, because that is the unit every write
/// of a versioned data source stamps the moment of its change in
/// ([`versioned::LAST_CHANGED_AT_ATTRIBUTE`]), and the one is what a client carries back as the
/// other.
const LAST_SYNC_MEMBER: &str = "lastSync";
const STARTED_AT_MEMBER: &str = "startedAt";
/// The members a BATCH request and its result carry: the tables it addresses, the keys a read
/// batch states per table, and the two members the result reports under.
const TABLES_MEMBER: &str = "tables";
const KEYS_MEMBER: &str = "keys";
const DATA_MEMBER: &str = "data";
const UNPROCESSED_ITEMS_MEMBER: &str = "unprocessedItems";
const UNPROCESSED_KEYS_MEMBER: &str = "unprocessedKeys";

/// The `operation` a request object names each call this data source serves by, which is also
/// the name a refusal about the request states the operation by.
const GET_ITEM_OPERATION: &str = "GetItem";
const PUT_ITEM_OPERATION: &str = "PutItem";
const UPDATE_ITEM_OPERATION: &str = "UpdateItem";
const DELETE_ITEM_OPERATION: &str = "DeleteItem";
const QUERY_OPERATION: &str = "Query";
const SCAN_OPERATION: &str = "Scan";
const SYNC_OPERATION: &str = "Sync";
const BATCH_GET_ITEM_OPERATION: &str = "BatchGetItem";
const BATCH_PUT_ITEM_OPERATION: &str = "BatchPutItem";
const BATCH_DELETE_ITEM_OPERATION: &str = "BatchDeleteItem";
const TRANSACT_GET_ITEMS_OPERATION: &str = "TransactGetItems";
const TRANSACT_WRITE_ITEMS_OPERATION: &str = "TransactWriteItems";

/// The values of the item a `PutItem` request writes beside the key it addresses.
const ATTRIBUTE_VALUES_MEMBER: &str = "attributeValues";

/// One field of the request object as a refusal about the request NAMES it: the path syntax
/// AppSync states a field by in those sentences, `$` then one bracketed segment per step down
/// into the object (`$[operation]`, `$[condition][expressionValues][:id]`).
fn field_path(segments: &[&str]) -> String {
    let mut path = String::from("$");
    for segment in segments {
        path.push('[');
        path.push_str(segment);
        path.push(']');
    }
    path
}

/// How a request object LEAVING OUT a field the operation it names takes is refused.
fn value_not_found(segments: &[&str]) -> String {
    format!("Value for field '{}' not found.", field_path(segments))
}

/// How an EXPRESSION BLOCK of the request object stated without the expression it holds over is
/// refused: the block is named by the path it was stated at, because what is incomplete is that
/// block rather than any one member of it.
fn requires_an_expression(member: &str) -> String {
    format!(
        "Expression block '{}' requires an expression",
        field_path(&[member])
    )
}

/// How an `operation` naming a call this data source does not serve is refused, and how an
/// entry of a transaction naming an action no transaction performs is.
fn unsupported_operation(named: &str) -> String {
    format!("Unsupported operation '{named}'.")
}

/// How a request object carrying a field the operation it names does NOT take is refused — a
/// condition on an entry of a batch among them, which no batched call holds over.
fn unsupported_element(segments: &[&str]) -> String {
    format!("Unsupported element '{}'.", field_path(segments))
}

/// How an operation addressing ONE item whose request states no key is refused, named by the
/// operation that needed it.
fn requires_a_key(operation: &str) -> String {
    format!("{operation} requires a key to be provided.")
}

/// How a BATCH operation whose request states NO `tables` member at all is refused: such a call
/// reads or writes the items of the tables its request names, and this one named nothing to name
/// them in.
fn requires_tables(operation: &str) -> String {
    format!("{operation} requires DynamoDB tables to be provided.")
}

/// How a BATCH operation that STATED its `tables` member but named no table in it is refused: the
/// member is there and holds nothing, so what the call is missing is a table of its own rather
/// than the member — the same distinction the expression blocks are held to
/// ([`requires_an_expression`]).
fn requires_at_least_one_table(operation: &str) -> String {
    format!("{operation} requires at least one DynamoDB table to be provided.")
}

/// How one ENTRY of a transaction naming no table is refused: such an entry addresses one
/// table of its own, so the refusal names the action that entry performs.
fn requires_a_table(performed: &str) -> String {
    format!("{performed} requires a DynamoDB table to be provided.")
}

/// How one ENTRY of a transaction addressing no item is refused.
///
/// The recorded refusal carries NO full stop ("TransactDeleteItem requires a key to be
/// provided"), unlike every sibling sentence here; it is the service's own wording for this
/// one fault, so it is written as answered rather than tidied to match the others.
fn transact_requires_a_key(performed: &str) -> String {
    format!("{performed} requires a key to be provided")
}

/// How an entry whose action is held to a CONDITION it does not state is refused — the check,
/// which performs nothing but that condition.
fn requires_a_condition(performed: &str) -> String {
    format!("{performed} requires a condition to be provided.")
}

/// How an UPDATE stating no expression is refused, whether it stands alone or inside a
/// transaction: an update makes the changes its expression states, so one stating none makes
/// no change at all.
fn requires_an_update(operation: &str) -> String {
    format!("{operation} requires an update expression to be provided.")
}

/// How a TRANSACTION whose request states no action at all is refused.
fn requires_transact_items(operation: &str, entry: &str) -> String {
    format!("{operation} requires at least one {entry} to be provided.")
}

/// How a value that has to be an ATTRIBUTE VALUE but is a plain one is refused: the field it
/// was stated at, and the JSON type that was carried there instead.
fn expected_an_object(segments: &[&str], carried: &Json) -> String {
    format!(
        "Expected JSON object for attribute value '{}' but got '{}' instead.",
        field_path(segments),
        json_type_name(carried)
    )
}

/// The JSON type of a value, as a refusal about it names that type.
fn json_type_name(carried: &Json) -> &'static str {
    match carried {
        Json::Null => "NULL",
        Json::Bool(_) => "BOOLEAN",
        Json::Number(_) => "NUMBER",
        Json::String(_) => "STRING",
        Json::Array(_) => "ARRAY",
        Json::Object(_) => "OBJECT",
    }
}

/// How a PARALLEL scan stating one of the two members a segment needs without the other is
/// refused: which segment is read has no meaning without how many there are, and neither has
/// the count without the segment.
const SEGMENT_WITHOUT_TOTAL_SEGMENTS: &str = "If Segment is provided, TotalSegments must be provided";
const TOTAL_SEGMENTS_WITHOUT_SEGMENT: &str = "If TotalSegments is provided, Segment must be provided";

/// The name the SDK layer that relayed a DynamoDB call reports that service by in the envelope
/// around a failed call ([`::service_common::relayed_refusal`]).
const RELAYED_SERVICE: &str = "DynamoDb";

/// How many TABLES one batch call may address, which is the limit of the map its own input
/// carries them in: `BatchGetItem`'s and `BatchWriteItem`'s `RequestItems` are `@length 1..100`
/// and `1..25` respectively in the called service's model, and the smaller of the two bounds
/// the map either batch is built from. A request naming more addresses more tables than one
/// call can carry, and is refused BEFORE the permissions of any of them are weighed — which is
/// what keeps that weighing bounded by the call rather than by a count the request chose. How
/// many ITEMS or KEYS each table carries is the called service's own bound, refused by that
/// service with its own sentence.
const MAX_BATCH_TABLES: usize = 25;

/// How many ACTIONS one transaction may carry: "TransactWriteItems is a synchronous write
/// operation that groups up to 100 action requests", which is also the `@length` maximum of
/// both operations' `TransactItems` in the called service's model. Refused before any action is
/// built, for the same reason.
const MAX_TRANSACT_ACTIONS: usize = 100;

/// How a list longer than the number of elements one call carries is refused: the CONSTRAINT it
/// broke, worded by the one renderer of that sentence in this tree
/// (`aws_smithy_schema_server`'s own violation rendering inside the envelope
/// `service_common::validation_message` states around it), reported as the refusal of the
/// service whose bound it is.
///
/// The bound belongs to the CALLED service — it is the `@length` maximum of that call's own
/// input — so the refusal is the one that service answers for it: its base exception, its
/// sentence, and the envelope the SDK layer states around a failed call ([`called`]). It is
/// asked HERE, before any entry is built or any permission weighed, because that is what keeps
/// the work this layer does bounded by the call rather than by a count the request chose.
fn too_many_elements(member: &str, max: usize) -> Refused {
    let clause = ::aws_smithy_schema_server::Violation {
        path: member.to_string(),
        kind: ::aws_smithy_schema_server::ViolationKind::MaxLength(
            i64::try_from(max).unwrap_or(i64::MAX),
        ),
        value: None,
        sensitive: true,
    }
    .message();
    let stated =
        ::service_common::validation_message::envelope_over(::std::slice::from_ref(&clause))
            .unwrap_or(clause);
    Refused {
        message: format!(
            "{stated}{}",
            ::service_common::relayed_refusal::relay_envelope_of(
                ::service_common::relayed_refusal::RelayedCall::once(
                    RELAYED_SERVICE,
                    REFUSED_STATUS,
                ),
                &minted_request_id(),
            )
        ),
        error_type: answered_error_type(BASE_EXCEPTION),
        data: None,
        document: None,
    }
}

/// The identifier a relayed message names a call NO answer came back for: the bound the request
/// broke is the called service's own, so the refusal is worded as that service's, and the id
/// stated for it is minted in the form that service spells its request ids in
/// ([`::service_common::unbroken_request_id`]) rather than the hyphenated form most services
/// report. Never derived from the request.
fn minted_request_id() -> String {
    ::service_common::unbroken_request_id::new_unbroken_request_id()
}

/// The status the called service answers a request it refused on its own input with, which is
/// the `httpError` its request-validation class carries.
const REFUSED_STATUS: u16 = 400;

/// The members of the result a selection answers with.
const ITEMS_MEMBER: &str = "items";
const SCANNED_COUNT_MEMBER: &str = "scannedCount";

/// The members of the DynamoDB input each call is made with, as that service's model names
/// them.
const TABLE_NAME_INPUT: &str = "TableName";
const KEY_INPUT: &str = "Key";
const ITEM_INPUT: &str = "Item";
const INDEX_NAME_INPUT: &str = "IndexName";
const LIMIT_INPUT: &str = "Limit";
const SELECT_INPUT: &str = "Select";
const SEGMENT_INPUT: &str = "Segment";
const TOTAL_SEGMENTS_INPUT: &str = "TotalSegments";
const CONSISTENT_READ_INPUT: &str = "ConsistentRead";
const SCAN_INDEX_FORWARD_INPUT: &str = "ScanIndexForward";
const RETURN_VALUES_INPUT: &str = "ReturnValues";
const EXCLUSIVE_START_KEY_INPUT: &str = "ExclusiveStartKey";
const UPDATE_EXPRESSION_INPUT: &str = "UpdateExpression";
const CONDITION_EXPRESSION_INPUT: &str = "ConditionExpression";
const KEY_CONDITION_EXPRESSION_INPUT: &str = "KeyConditionExpression";
const FILTER_EXPRESSION_INPUT: &str = "FilterExpression";
const PROJECTION_EXPRESSION_INPUT: &str = "ProjectionExpression";
const EXPRESSION_NAMES_INPUT: &str = "ExpressionAttributeNames";
const EXPRESSION_VALUES_INPUT: &str = "ExpressionAttributeValues";
/// The members a batch call's own input carries: the per-table map, the write requests it
/// holds and the keys a read batch states.
const REQUEST_ITEMS_INPUT: &str = "RequestItems";
const PUT_REQUEST_INPUT: &str = "PutRequest";
const DELETE_REQUEST_INPUT: &str = "DeleteRequest";
const KEYS_INPUT: &str = "Keys";

/// The values `ReturnValues` takes for the two calls whose result is an item they did not
/// read: the item as it now stands after an update, and as it stood before a delete.
const ALL_NEW: &str = "ALL_NEW";
const ALL_OLD: &str = "ALL_OLD";

/// The members of the output each call answers with.
const ITEM_OUTPUT: &str = "Item";
const ATTRIBUTES_OUTPUT: &str = "Attributes";
const ITEMS_OUTPUT: &str = "Items";
const SCANNED_COUNT_OUTPUT: &str = "ScannedCount";
const LAST_EVALUATED_KEY_OUTPUT: &str = "LastEvaluatedKey";
/// The members a batch call's own answer carries: what each table answered, and what it did
/// not get to.
const RESPONSES_OUTPUT: &str = "Responses";
const UNPROCESSED_ITEMS_OUTPUT: &str = "UnprocessedItems";
const UNPROCESSED_KEYS_OUTPUT: &str = "UnprocessedKeys";

/// The members an AWS JSON refusal names its class and states its sentence in.
const ERROR_TYPE_MEMBER: &str = "__type";
const ERROR_MESSAGE_MEMBER: &str = "message";
const ERROR_MESSAGE_MEMBER_CAPITALISED: &str = "Message";

/// The error class a call no identity-based policy allows is refused with, which every AWS
/// service words an authorization refusal as; DynamoDB's own model declares no error for it,
/// so a client raises it as that service's base exception ([`answered_error_type`]).
const ACCESS_DENIED_EXCEPTION: &str = "AccessDeniedException";

/// The `errorType` a step's failure is reported under, the two forms
/// [`super::event_bridge`]'s own errors carry: a request the data source cannot act on is a
/// failure of the resolver's own definition, so it is reported as one of that code
/// ([`super::data_source_role::REQUEST_FAULT_ERROR_TYPE`], the one spelling every calling data
/// source of this endpoint states it in); a refusal the OWNING service answered is reported as
/// that service and the class of the exception its client raised, the `<service>:<class>` form
/// a downstream refusal is read by.
const REQUEST_ERROR_TYPE: &str = super::data_source_role::REQUEST_FAULT_ERROR_TYPE;
const ANSWERED_ERROR_TYPE_PREFIX: &str = "DynamoDB:";

/// The `errorType` an ARGUMENT of the request this endpoint cannot read is reported under:
/// the value the request carried is not well formed, which is neither a definition the data
/// source cannot act on nor anything the called service answered, so a client reads it as the
/// argument to correct — and drops it — rather than as a failure to retry.
const ILLEGAL_ARGUMENT_ERROR_TYPE: &str = "IllegalArgument";

/// The sentences a step that did not resolve states.
///
/// A request this data source cannot act on is refused in AppSync's OWN wording for that
/// fault ([`value_not_found`] and its siblings), so the sentences here are the few faults
/// those do not word: a data source configured with no table at all, a value carried at the
/// wrong JSON type, and a call this emulator could not place. Each names the rule the request
/// broke and ends in the member of the request object a client has to correct; nothing of one
/// request's own values is written into them.
const NO_TABLE: &str = "No table is configured for the AMAZON_DYNAMODB data source";
const A_BATCH_TABLE_IS_A_LIST: &str =
    "A write batch states the items or keys of each table it addresses as a list in";
const A_BATCH_TABLE_IS_NOT_EMPTY: &str =
    "A batch addresses at least one item of every table it names, and none is stated in";
const A_MEMBER_IS_A_MAP: &str =
    "This member of an AMAZON_DYNAMODB request is a JSON object, which is not what is carried \
     at";
const A_FLAG_IS_A_BOOLEAN: &str =
    "This member of an AMAZON_DYNAMODB request is true or false, which is not what is carried \
     at";
const A_COUNT_IS_A_NUMBER: &str =
    "This member of an AMAZON_DYNAMODB request is a whole number, which is not what is carried \
     at";
const NO_CALLER_CREDENTIALS: &str =
    "This AMAZON_DYNAMODB data source reaches its table with the credentials of the caller, and \
     this request presented none, so no call was made.";
const AN_EXPRESSION_IS_TEXT: &str =
    "An expression of an AMAZON_DYNAMODB request is text, which is not what is carried at";
const NOT_SIGNED: &str = "This field's DynamoDB call could not be signed, so none was made:";
const NOT_CALLED: &str = "This field's DynamoDB call could not be made:";
const NO_SUCH_SERVICE: &str =
    "This field's DynamoDB call reached no Amazon DynamoDB in this emulator, so the table was \
     not read.";
const NOT_ANSWERED: &str = "This field's DynamoDB call did not succeed.";
const UNKNOWN_ERROR_CODE: &str = "Unknown";

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: every attribute value of an answer is unmarshalled to the plain value it holds,
    /// a list and a map through the same reading, and a number — which DynamoDB carries as
    /// text — as the number it stands for. The rows span the attribute types DynamoDB holds a
    /// value under.
    #[test]
    fn an_answers_attribute_values_are_read_as_the_values_they_hold() {
        let rows: &[(&str, Json, Json)] = &[
            ("a string", json!({"S": "alpha"}), json!("alpha")),
            ("a whole number", json!({"N": "7"}), json!(7)),
            ("a fractional number", json!({"N": "1.5"}), json!(1.5)),
            ("a boolean", json!({"BOOL": false}), json!(false)),
            ("a null", json!({"NULL": true}), Json::Null),
            ("binary", json!({"B": "YWI="}), json!("YWI=")),
            (
                "a list of mixed values",
                json!({"L": [{"S": "a"}, {"N": "2"}, {"NULL": true}]}),
                json!(["a", 2, Json::Null]),
            ),
            (
                "a nested map",
                json!({"M": {"inner": {"M": {"deep": {"S": "value"}}}}}),
                json!({"inner": {"deep": "value"}}),
            ),
            (
                "a string set",
                json!({"SS": ["a", "b"]}),
                json!(["a", "b"]),
            ),
            ("a number set", json!({"NS": ["1", "2"]}), json!([1, 2])),
            (
                "an item, which is a map of attribute values",
                json!({"id": {"S": "A-1"}, "count": {"N": "3"}}),
                json!({"id": "A-1", "count": 3}),
            ),
        ];
        for (case, held, expected) in rows {
            let read = plain_value(held);
            assert_eq!(
                &read, expected,
                "case {case:?}: expected {expected}, got {read}"
            );
        }
    }

    /// RULE: the request object's `operation` says which call is made, and every attribute
    /// value it carries travels into that call's own input unchanged. The rows span the
    /// operations this data source serves.
    #[test]
    fn each_operation_builds_the_call_dynamodb_takes() {
        let key = json!({"id": {"S": "A-1"}});
        let rows: &[(&str, Json, Json)] = &[
            (
                "a GetItem of one key",
                json!({"operation": "GetItem", "key": key.clone(), "consistentRead": true}),
                json!({"TableName": "items", "Key": key.clone(), "ConsistentRead": true}),
            ),
            (
                "a PutItem of a key and its values",
                json!({
                    "operation": "PutItem",
                    "key": key.clone(),
                    "attributeValues": {"title": {"S": "first"}, "count": {"N": 3}},
                }),
                json!({
                    "TableName": "items",
                    // Every number travels as the TEXT of that number, which is the form the
                    // called service's own input takes.
                    "Item": {"id": {"S": "A-1"}, "title": {"S": "first"}, "count": {"N": "3"}},
                }),
            ),
            (
                "an UpdateItem with a condition",
                json!({
                    "operation": "UpdateItem",
                    "key": key.clone(),
                    "update": {
                        "expression": "SET #t = :t",
                        "expressionNames": {"#t": "title"},
                        "expressionValues": {":t": {"S": "next"}},
                    },
                    "condition": {
                        "expression": "attribute_exists(id)",
                    },
                }),
                json!({
                    "TableName": "items",
                    "Key": key.clone(),
                    "UpdateExpression": "SET #t = :t",
                    "ExpressionAttributeNames": {"#t": "title"},
                    "ExpressionAttributeValues": {":t": {"S": "next"}},
                    "ConditionExpression": "attribute_exists(id)",
                    "ReturnValues": "ALL_NEW",
                }),
            ),
            (
                "a DeleteItem of one key",
                json!({"operation": "DeleteItem", "key": key.clone()}),
                json!({"TableName": "items", "Key": key.clone(), "ReturnValues": "ALL_OLD"}),
            ),
            (
                "a Query whose filter contributes its own values",
                json!({
                    "operation": "Query",
                    "index": "by-owner",
                    "limit": 2,
                    "scanIndexForward": false,
                    "query": {
                        "expression": "#o = :o",
                        "expressionNames": {"#o": "owner"},
                        "expressionValues": {":o": {"S": "ada"}},
                    },
                    "filter": {
                        "expression": "#t = :t",
                        "expressionNames": {"#t": "title"},
                        "expressionValues": {":t": {"S": "first"}},
                    },
                }),
                json!({
                    "TableName": "items",
                    "IndexName": "by-owner",
                    "Limit": 2,
                    "ScanIndexForward": false,
                    "KeyConditionExpression": "#o = :o",
                    "FilterExpression": "#t = :t",
                    "ExpressionAttributeNames": {"#o": "owner", "#t": "title"},
                    "ExpressionAttributeValues": {":o": {"S": "ada"}, ":t": {"S": "first"}},
                }),
            ),
            (
                "a Scan of one segment",
                json!({
                    "operation": "Scan",
                    "segment": 0,
                    "totalSegments": 2,
                    "select": "ALL_ATTRIBUTES",
                }),
                json!({
                    "TableName": "items",
                    "Segment": 0,
                    "TotalSegments": 2,
                    "Select": "ALL_ATTRIBUTES",
                }),
            ),
            (
                "a delta Sync of the changes after one moment",
                json!({"operation": "Sync", "lastSync": 1_700_000_000_000_i64, "limit": 2}),
                json!({
                    "TableName": "items",
                    "Limit": 2,
                    // The rows selected are the ones whose last change is later than the
                    // moment the caller synced at, which is an attribute of the rows.
                    "FilterExpression": "#appsyncSystemSince > :appsyncSystemSince",
                    "ExpressionAttributeNames": {"#appsyncSystemSince": "_lastChangedAt"},
                    "ExpressionAttributeValues": {
                        ":appsyncSystemSince": {"N": "1700000000000"},
                    },
                }),
            ),
            (
                "the same moment carried as a fractional number, as a timestamp field renders \
                 one",
                json!({"operation": "Sync", "lastSync": 1_700_000_000_000.0_f64, "limit": 2}),
                json!({
                    "TableName": "items",
                    "Limit": 2,
                    "FilterExpression": "#appsyncSystemSince > :appsyncSystemSince",
                    "ExpressionAttributeNames": {"#appsyncSystemSince": "_lastChangedAt"},
                    "ExpressionAttributeValues": {
                        ":appsyncSystemSince": {"N": "1700000000000"},
                    },
                }),
            ),
            (
                "a delta Sync of a client that holds nothing yet, which selects the whole table",
                json!({"operation": "Sync"}),
                json!({"TableName": "items"}),
            ),
            (
                "a delta Sync whose own filter holds beside the moment it syncs from",
                json!({
                    "operation": "Sync",
                    "lastSync": 10,
                    "filter": {
                        "expression": "#o = :o OR #o = :p",
                        "expressionNames": {"#o": "owner"},
                        "expressionValues": {":o": {"S": "ada"}, ":p": {"S": "bob"}},
                    },
                }),
                json!({
                    "TableName": "items",
                    "FilterExpression":
                        "(#o = :o OR #o = :p) AND #appsyncSystemSince > :appsyncSystemSince",
                    "ExpressionAttributeNames": {
                        "#o": "owner",
                        "#appsyncSystemSince": "_lastChangedAt",
                    },
                    "ExpressionAttributeValues": {
                        ":o": {"S": "ada"},
                        ":p": {"S": "bob"},
                        ":appsyncSystemSince": {"N": "10"},
                    },
                }),
            ),
        ];
        for (case, requested, expected) in rows {
            let operation = requested
                .get(OPERATION_MEMBER)
                .and_then(Json::as_str)
                .expect("the case names an operation");
            let call = Call::named(operation)
                .unwrap_or_else(|| panic!("case {case:?}: {operation} must be served"));
            let built = call
                .wire_request("items", requested)
                .unwrap_or_else(|refusal| panic!("case {case:?}: expected a call, got {refusal:?}"));
            assert_eq!(
                &built, expected,
                "case {case:?}: expected {expected}, got {built}"
            );
        }
    }

    /// RULE: a request this data source cannot act on is refused BEFORE any call, naming the
    /// member of the request object to correct. The rows span the members each operation needs.
    #[test]
    fn a_request_missing_what_its_operation_takes_is_refused() {
        let rows: &[(&str, Json, &str)] = &[
            (
                "a GetItem with no key",
                json!({"operation": "GetItem"}),
                "GetItem requires a key to be provided.",
            ),
            (
                "a PutItem addressing no item",
                json!({"operation": "PutItem", "attributeValues": {"n": {"N": 1}}}),
                "PutItem requires a key to be provided.",
            ),
            (
                "an UpdateItem with no update expression",
                json!({"operation": "UpdateItem", "key": {"id": {"S": "A-1"}}}),
                "UpdateItem requires an update expression to be provided.",
            ),
            (
                "a Query with no key condition",
                json!({"operation": "Query"}),
                "Value for field '$[query][expression]' not found.",
            ),
            (
                "a Query stating a key condition block without its expression",
                json!({"operation": "Query", "query": {"expressionValues": {}}}),
                "Expression block '$[query]' requires an expression",
            ),
            (
                "a Scan whose filter states no expression",
                json!({"operation": "Scan", "filter": {"expressionValues": {}}}),
                "Expression block '$[filter]' requires an expression",
            ),
            (
                "a Scan whose filter block is empty",
                json!({"operation": "Scan", "filter": {}}),
                "Expression block '$[filter]' requires an expression",
            ),
            (
                "a GetItem whose projection states no expression",
                json!({
                    "operation": "GetItem",
                    "key": {"id": {"S": "A-1"}},
                    "projection": {"expressionNames": {"#n": "n"}},
                }),
                "Expression block '$[projection]' requires an expression",
            ),
            (
                "a PutItem whose condition states no expression",
                json!({
                    "operation": "PutItem",
                    "key": {"id": {"S": "A-1"}},
                    "condition": {"expressionValues": {":n": {"N": 1}}},
                }),
                "Expression block '$[condition]' requires an expression",
            ),
            (
                "a condition parameterised by a value that is no attribute value",
                json!({
                    "operation": "PutItem",
                    "key": {"id": {"S": "A-1"}},
                    "condition": {
                        "expression": "#n = :n",
                        "expressionValues": {":n": "plain"},
                    },
                }),
                "Expected JSON object for attribute value '$[condition][expressionValues][:n]' \
                 but got 'STRING' instead.",
            ),
            (
                "a parallel Scan naming a segment but not how many there are",
                json!({"operation": "Scan", "segment": 0}),
                "If Segment is provided, TotalSegments must be provided",
            ),
            (
                "a parallel Scan naming how many segments there are but not which one",
                json!({"operation": "Scan", "totalSegments": 2}),
                "If TotalSegments is provided, Segment must be provided",
            ),
            (
                "a BatchGetItem stating no tables member at all",
                json!({"operation": "BatchGetItem"}),
                "BatchGetItem requires DynamoDB tables to be provided.",
            ),
            (
                "a BatchGetItem whose tables member names no table",
                json!({"operation": "BatchGetItem", "tables": {}}),
                "BatchGetItem requires at least one DynamoDB table to be provided.",
            ),
            (
                "a BatchPutItem stating no tables member at all",
                json!({"operation": "BatchPutItem"}),
                "BatchPutItem requires DynamoDB tables to be provided.",
            ),
            (
                "a BatchPutItem whose tables member names no table",
                json!({"operation": "BatchPutItem", "tables": {}}),
                "BatchPutItem requires at least one DynamoDB table to be provided.",
            ),
            (
                "a BatchGetItem entry holding over a condition",
                json!({"operation": "BatchGetItem", "tables": {"items": {
                    "keys": [{"id": {"S": "A-1"}}],
                    "condition": {"expression": "attribute_exists(id)"},
                }}}),
                "Unsupported element '$[condition]'.",
            ),
        ];
        for (case, requested, expected) in rows {
            let operation = requested
                .get(OPERATION_MEMBER)
                .and_then(Json::as_str)
                .expect("the case names an operation");
            let call = Call::named(operation)
                .unwrap_or_else(|| panic!("case {case:?}: {operation} must be served"));
            let refused = call.wire_request("items", requested);
            let refusal = refused
                .as_ref()
                .err()
                .unwrap_or_else(|| panic!("case {case:?}: expected a refusal, got {refused:?}"));
            assert_eq!(
                refusal.message, *expected,
                "case {case:?}: expected {expected:?}, got {refusal:?}"
            );
            assert_eq!(
                refusal.error_type, REQUEST_ERROR_TYPE,
                "case {case:?}: expected the class of a definition this data source cannot act \
                 on, got {refusal:?}"
            );
        }
        // The members whose VALUE is of the wrong JSON type are refused by that member too.
        let mistyped: &[(&str, Json, &str)] = &[
            (
                "a Scan whose filter is not an object",
                json!({"operation": "Scan", "filter": "attribute_exists(id)"}),
                "filter",
            ),
            (
                "a Scan whose limit is no whole number",
                json!({"operation": "Scan", "limit": "ten"}),
                "limit",
            ),
            (
                "a Sync whose lastSync is no whole number of milliseconds",
                json!({"operation": "Sync", "lastSync": "yesterday"}),
                "lastSync",
            ),
            (
                "a GetItem whose consistentRead is no flag",
                json!({"operation": "GetItem", "key": {"id": {"S": "A-1"}}, "consistentRead": 1}),
                "consistentRead",
            ),
        ];
        for (case, requested, member) in mistyped {
            let operation = requested
                .get(OPERATION_MEMBER)
                .and_then(Json::as_str)
                .expect("the case names an operation");
            let call = Call::named(operation)
                .unwrap_or_else(|| panic!("case {case:?}: {operation} must be served"));
            let refused = call.wire_request("items", requested);
            let refusal = refused
                .as_ref()
                .err()
                .unwrap_or_else(|| panic!("case {case:?}: expected a refusal, got {refused:?}"));
            assert!(
                refusal.message.ends_with(&format!("{member}.")),
                "case {case:?}: expected a refusal naming {member}, got {refusal:?}"
            );
        }
        // And an operation no DynamoDB data source serves is refused as the operation it
        // named, while the two TRANSACTIONS are operations it does serve.
        assert!(
            Call::named("putItem").is_none(),
            "case an operation this data source does not serve: expected no call"
        );
        assert_eq!(
            unsupported_operation("putItem"),
            "Unsupported operation 'putItem'.",
            "case a mis-cased operation name: expected AppSync's own sentence"
        );
        assert_eq!(
            value_not_found(&[OPERATION_MEMBER]),
            "Value for field '$[operation]' not found.",
            "case a request naming no operation: expected AppSync's own sentence"
        );
        for transaction in ["TransactGetItems", "TransactWriteItems"] {
            assert!(
                Call::named(transaction).is_some(),
                "case {transaction:?}: expected a call this data source serves"
            );
        }
    }

    /// RULE: a selection carrying a pagination token this endpoint did not mint is refused as
    /// an ILLEGAL ARGUMENT of the request, under the one fixed sentence AWS states for a token
    /// it cannot read and with nothing of the value carried — so a client can tell the argument
    /// to drop from a failure to retry; a token this endpoint DID mint continues the page it
    /// stands for. The rows span both operations that take a token and the forms a value that
    /// is no token of this endpoint takes.
    #[test]
    fn a_pagination_token_this_endpoint_did_not_mint_is_refused_as_an_illegal_argument() {
        use ::base64::Engine as _;

        let carried: &[(&str, Json)] = &[
            ("text of no payload at all", json!("not-a-token")),
            ("the empty token", json!("")),
            (
                "a payload that decodes to no document",
                json!(::base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("{not json")),
            ),
            (
                "a payload that decodes to a document that is no key",
                json!(::base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("[1, 2]")),
            ),
            ("a value that is no text", json!(7)),
            ("a value that is a document", json!({"id": {"S": "A-1"}})),
        ];
        for operation in ["Query", "Scan", "Sync"] {
            let call = Call::named(operation).expect("the operation must be served");
            for (form, token) in carried {
                let case = format!("{operation} carrying {form}");
                let requested = json!({
                    "operation": operation,
                    "query": {"expression": "#k = :k"},
                    NEXT_TOKEN_MEMBER: token,
                });
                let refused = call.wire_request("items", &requested);
                let refusal = refused
                    .as_ref()
                    .err()
                    .unwrap_or_else(|| panic!("case {case:?}: expected a refusal, got {refused:?}"));
                assert_eq!(
                    (refusal.error_type.as_str(), refusal.message.as_str()),
                    (
                        ILLEGAL_ARGUMENT_ERROR_TYPE,
                        crate::state::INVALID_PAGINATION_TOKEN_MESSAGE
                    ),
                    "case {case:?}: expected the illegal-argument refusal, got {refusal:?}"
                );
            }
            // And the token this endpoint MINTS for a page continues from the key it stands
            // for, so the refusal is about the value and not about the member.
            let key = json!({"id": {"S": "A-1"}});
            let built = call
                .wire_request(
                    "items",
                    &json!({
                        "operation": operation,
                        "query": {"expression": "#k = :k"},
                        NEXT_TOKEN_MEMBER: encoded_token(&key),
                    }),
                )
                .unwrap_or_else(|refusal| {
                    panic!("case {operation} carrying a minted token: got {refusal:?}")
                });
            assert_eq!(
                built[EXCLUSIVE_START_KEY_INPUT], key,
                "case {operation} carrying a minted token: expected the page to continue from \
                 the key it stands for, got {built}"
            );
        }
    }

    /// RULE: a BATCH operation addresses the tables its own request names — the items each
    /// writes, the keys each removes or reads — and what it came to is reported per table.
    #[test]
    fn a_batch_operation_addresses_the_tables_its_request_names() {
        let item = |id: &str| json!({"id": {"S": id}, "value": {"N": 7}});
        // The rows differ along the batch (write of items, delete of keys, read of keys), how
        // many tables it names and how many entries each carries.
        let put = Call::named("BatchPutItem").expect("BatchPutItem must be served");
        let built = put
            .wire_request(
                "items",
                &json!({"tables": {"items": [item("A-1"), item("A-2")]}}),
            )
            .unwrap_or_else(|refusal| panic!("the put batch must build: {refusal:?}"));
        assert_eq!(
            built,
            json!({"RequestItems": {"items": [
                {"PutRequest": {"Item": {"id": {"S": "A-1"}, "value": {"N": "7"}}}},
                {"PutRequest": {"Item": {"id": {"S": "A-2"}, "value": {"N": "7"}}}},
            ]}}),
            "a put batch must carry one put request per item, got {built}"
        );
        // What it came to is the items it carried, per table, beside what was not processed —
        // which is stated for every table the REQUEST named, the empty list where the call got
        // to all of that table's writes.
        let read = put.read_answer(&Json::Null, &built, &json!({}));
        assert_eq!(
            read,
            json!({
                "data": {"items": [
                    {"id": "A-1", "value": 7},
                    {"id": "A-2", "value": 7},
                ]},
                "unprocessedItems": {"items": []},
            }),
            "a put batch must report the items it wrote per table, got {read}"
        );

        let delete = Call::named("BatchDeleteItem").expect("BatchDeleteItem must be served");
        let built = delete
            .wire_request("items", &json!({"tables": {"items": [{"id": {"S": "A-1"}}]}}))
            .unwrap_or_else(|refusal| panic!("the delete batch must build: {refusal:?}"));
        assert_eq!(
            built,
            json!({"RequestItems": {"items": [
                {"DeleteRequest": {"Key": {"id": {"S": "A-1"}}}},
            ]}}),
            "a delete batch must carry one delete request per key, got {built}"
        );

        let get = Call::named("BatchGetItem").expect("BatchGetItem must be served");
        let built = get
            .wire_request(
                "items",
                &json!({"tables": {
                    "items": {
                        "keys": [{"id": {"S": "A-1"}}, {"id": {"S": "A-2"}}],
                        "consistentRead": true,
                    },
                    "others": {"keys": [{"id": {"S": "B-1"}}]},
                }}),
            )
            .unwrap_or_else(|refusal| panic!("the get batch must build: {refusal:?}"));
        assert_eq!(
            built,
            json!({"RequestItems": {
                "items": {
                    "Keys": [{"id": {"S": "A-1"}}, {"id": {"S": "A-2"}}],
                    "ConsistentRead": true,
                },
                "others": {"Keys": [{"id": {"S": "B-1"}}]},
            }}),
            "a get batch must carry the keys of every table it names, got {built}"
        );
        // One slot per key ASKED FOR, in the request's own order: the table answered an item
        // for the second of the two keys only, and the other table's one key was not got to.
        let read = get.read_answer(
            &Json::Null,
            &built,
            &json!({
                "Responses": {"items": [{"id": {"S": "A-2"}, "value": {"N": "7"}}], "others": []},
                "UnprocessedKeys": {"others": {"Keys": [{"id": {"S": "B-1"}}]}},
            }),
        );
        assert_eq!(
            read,
            json!({
                "data": {
                    "items": [Json::Null, {"id": "A-2", "value": 7}],
                    "others": [Json::Null],
                },
                "unprocessedKeys": {"items": [], "others": [{"id": "B-1"}]},
            }),
            "a get batch must report one slot per requested key per table, got {read}"
        );

        // Every batch names the tables it addresses, and those are the tables the call's
        // permissions are weighed on; a request naming none is refused.
        assert_eq!(
            put.tables(
                "configured",
                &json!({"tables": {"items": [], "others": []}})
            ),
            vec!["items".to_string(), "others".to_string()],
            "a batch is weighed on the tables its request names"
        );
        assert_eq!(
            Call::GetItem.tables("configured", &json!({})),
            vec!["configured".to_string()],
            "a single-item call is weighed on the table the data source was configured with"
        );
        let refused = put.wire_request("items", &json!({"operation": "BatchPutItem"}));
        assert!(
            refused.is_err_and(|refusal| refusal.message
                == "BatchPutItem requires DynamoDB tables to be provided."),
            "a batch naming no table must be refused as AppSync words it"
        );
    }

    /// RULE: how many items one batch may carry is the CALLED service's own bound, so a batch
    /// past it is built and refused by that service — with that service's own sentence — while
    /// a batch naming a table it addresses nothing of is refused here, because such a request
    /// states no work for a table it named.
    #[test]
    fn a_batch_past_the_limit_of_its_own_call_is_left_to_the_service_that_bounds_it() {
        let items = |count: usize| -> Json {
            Json::Array(
                (0..count)
                    .map(|at| json!({"id": {"S": format!("A-{at}")}}))
                    .collect(),
            )
        };
        let write = |tables: Json| {
            Call::named("BatchPutItem")
                .expect("BatchPutItem must be served")
                .wire_request("items", &json!({"tables": tables}))
        };
        let read = |tables: Json| {
            Call::named("BatchGetItem")
                .expect("BatchGetItem must be served")
                .wire_request("items", &json!({"tables": tables}))
        };
        // The rows sit at the bound each call publishes, one past it, and one past it ACROSS
        // two tables: every one of them is a call to make, because the bound belongs to the
        // service that serves it.
        let keys = |count: usize| json!({"keys": items(count)});
        let rows: &[(&str, bool, Json)] = &[
            ("a write batch at the documented bound", true, json!({"items": items(25)})),
            ("a write batch one past it", true, json!({"items": items(26)})),
            (
                "a write batch past it across two tables",
                true,
                json!({"items": items(25), "others": items(1)}),
            ),
            ("a read batch at the documented bound", false, json!({"items": keys(100)})),
            ("a read batch one past it", false, json!({"items": keys(101)})),
            (
                "a read batch past it across two tables",
                false,
                json!({"items": keys(100), "others": keys(1)}),
            ),
        ];
        for (case, writes, tables) in rows {
            let built = if *writes {
                write(tables.clone())
            } else {
                read(tables.clone())
            };
            assert!(
                built.is_ok(),
                "case {case:?}: expected the call to be made, got {built:?}"
            );
        }
        // A table a batch names but addresses nothing of states no work at all, so it is
        // refused by that member.
        assert!(
            write(json!({"items": []})).is_err(),
            "a write batch naming a table it addresses nothing of must be refused"
        );
        assert!(
            read(json!({"items": keys(0)})).is_err(),
            "a read batch naming a table it reads nothing of must be refused"
        );
    }

    /// RULE: the token a selection reports stands for the key the page ended on, and a token
    /// handed back continues from that very key — so the two are one round trip. The rows
    /// differ along the key's own attributes.
    #[test]
    fn a_pagination_token_round_trips_the_key_the_page_ended_on() {
        let rows: &[(&str, Json)] = &[
            ("a single string key", json!({"id": {"S": "A-1"}})),
            (
                "a composite key",
                json!({"owner": {"S": "ada"}, "seq": {"N": "12"}}),
            ),
        ];
        for (case, key) in rows {
            let token = encoded_token(key);
            let decoded = decoded_token(&token);
            assert_eq!(
                decoded.as_ref(),
                Some(key),
                "case {case:?}: expected the key back, got {decoded:?}"
            );
            assert!(
                !token.contains('{'),
                "case {case:?}: expected an opaque token, got {token:?}"
            );
        }
    }

    /// RULE: the result the response half is handed is what the call answered — the item for a
    /// single-item operation, `null` where there was none, and the page for a selection.
    #[test]
    fn the_result_is_what_the_call_answered() {
        let read = Call::GetItem.read_answer(
            &Json::Null,
            &Json::Null,
            &json!({"Item": {"id": {"S": "A-1"}}}),
        );
        assert_eq!(
            read,
            json!({"id": "A-1"}),
            "case an item that is there: expected the item, got {read}"
        );
        let missing = Call::GetItem.read_answer(&Json::Null, &Json::Null, &json!({}));
        assert_eq!(
            missing,
            Json::Null,
            "case an item that is not there: expected null, got {missing}"
        );
        let page = Call::Query.read_answer(
            &Json::Null,
            &Json::Null,
            &json!({
                "Items": [{"id": {"S": "A-1"}}],
                "ScannedCount": 3,
                "LastEvaluatedKey": {"id": {"S": "A-1"}},
            }),
        );
        assert_eq!(
            page["items"],
            json!([{"id": "A-1"}]),
            "case a page of one item: expected the item, got {page}"
        );
        assert_eq!(
            page["scannedCount"],
            json!(3),
            "case a page of one item: expected the count it examined, got {page}"
        );
        // The cursor the page carries at this point is the KEY the call stopped at: it is
        // replaced by the opaque token that continues the selection before the page leaves the
        // module ([`continued`]), which the suite drives end to end.
        assert_eq!(
            page["nextToken"],
            json!({"id": {"S": "A-1"}}),
            "case a page with more to read: expected the key it ended on, got {page}"
        );
        let read_to_the_end = Call::Query.read_answer(
            &Json::Null,
            &Json::Null,
            &json!({"Items": [{"id": {"S": "A-1"}}], "ScannedCount": 1}),
        );
        assert_eq!(
            read_to_the_end["nextToken"],
            Json::Null,
            "case a selection read to its end: expected no cursor, got {read_to_the_end}"
        );
        let written = Call::PutItem.read_answer(
            &Json::Null,
            &json!({"TableName": "items", "Item": {"id": {"S": "A-1"}, "n": {"N": "2"}}}),
            &json!({}),
        );
        assert_eq!(
            written,
            json!({"id": "A-1", "n": 2}),
            "case a put: expected the item it wrote, got {written}"
        );
        // A delta sync's page is the rows it read and the cursor that continues them, read the
        // same way a selection's is.
        let synced = Call::Sync.read_answer(
            &Json::Null,
            &Json::Null,
            &json!({
                "Items": [
                    {"id": {"S": "A-1"}, "_version": {"N": "2"}},
                    {"id": {"S": "A-2"}, "_version": {"N": "3"}, "_deleted": {"BOOL": true}},
                ],
                "LastEvaluatedKey": {"id": {"S": "A-2"}},
            }),
        );
        assert_eq!(
            synced["items"],
            json!([
                {"id": "A-1", "_version": 2},
                // The tombstone a versioned delete left travels in the page, marked deleted,
                // which is how a client observes the removal.
                {"id": "A-2", "_version": 3, "_deleted": true},
            ]),
            "case a delta sync: expected the changed rows, got {synced}"
        );
        assert_eq!(
            synced["nextToken"],
            json!({"id": {"S": "A-2"}}),
            "case a delta sync with more to read: expected the key it ended on, got {synced}"
        );
    }

    /// RULE: a refusal the called service answered is reported as that service and its own
    /// error class, whatever spelling the answer carries its sentence under.
    #[test]
    fn a_refusal_the_service_answered_is_reported_as_its_own_class() {
        let rows: &[(&str, Json, &str, &str)] = &[
            (
                "a condition that did not hold, which the model declares",
                json!({
                    "__type": "com.amazonaws.dynamodb#ConditionalCheckFailedException",
                    "message": "The conditional request failed",
                }),
                "DynamoDB:ConditionalCheckFailedException",
                "The conditional request failed",
            ),
            (
                "a table that is not there, under the capitalised spelling",
                json!({
                    "__type": "ResourceNotFoundException",
                    "Message": "Requested resource not found",
                }),
                "DynamoDB:ResourceNotFoundException",
                "Requested resource not found",
            ),
            (
                "an authorization refusal, which the model declares no error for",
                json!({
                    "__type": "com.amazon.coral.service#AccessDeniedException",
                    "message": "User: a is not authorized to perform: dynamodb:GetItem",
                }),
                "DynamoDB:DynamoDbException",
                "User: a is not authorized to perform: dynamodb:GetItem",
            ),
            (
                "a request it could not read, which the model declares no error for either",
                json!({
                    "__type": "SerializationException",
                    "message": "NUMBER_VALUE cannot be converted to String",
                }),
                "DynamoDB:DynamoDbException",
                "NUMBER_VALUE cannot be converted to String",
            ),
            (
                "an answer naming no class at all",
                json!({}),
                "DynamoDB:DynamoDbException",
                NOT_ANSWERED,
            ),
        ];
        for (case, document, error_type, message) in rows {
            let read = (
                answered_error_type(&answered_code(document)),
                answered_message(document),
            );
            assert_eq!(
                (read.0.as_str(), read.1.as_str()),
                (*error_type, *message),
                "case {case:?}: expected {error_type} and {message:?}, got {read:?}"
            );
        }
    }
}
