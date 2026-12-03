// SPDX-License-Identifier: CC0-1.0

//! This front door's AUDIT leg: every call it serves is a management event of
//! `ivschat.amazonaws.com`, recorded in the account's event history where CloudTrail's
//! `LookupEvents` reads it.
//!
//! Every control-plane API call of an account is a management event — event history holds
//! the management calls of every service whether or not a trail exists — which makes the
//! recording a property of SERVING a call and not of any one operation. So it is not
//! written per handler: the shared wrapper ([`service_common::audited_operation`]) is handed
//! the deserialized input before the handler runs, the handler's own `Result` after, and the
//! rendered response last, and this module is only what THIS service contributes to each
//! record:
//!
//! * its `eventSource` ([`EVENT_SOURCE`]), which the model itself states
//!   (`smithy_query(query="service_info")` — `awsService.cloudTrailEventSource`);
//! * the Region the call was served in and the account it was served for;
//! * the request members whose values its records WITHHOLD and the mask it withholds them
//!   behind ([`masked_members`], [`RECORDED_MASK`]);
//! * the document its records carry for a call it REFUSED, which this service answers a
//!   failure in ([`AuditedService::recorded_answer`], built by
//!   `super::error_document::recorded_refusal`);
//! * the one member its WIRE carries differently from the shape it declares
//!   ([`query_string_members`]); and
//! * which operations REPORT state and which CHANGE it — the one fact a record cannot read
//!   off a request, which this model states itself ([`records_read_only`]).
//!
//! Every request this service claims for a modelled operation reaches [`audited_table`],
//! because that is the table its definition answers `Service::override_operation` from — so
//! no such request can be served by a path that records nothing. A call the request envelope
//! REFUSES ahead of its handler has no typed call for the wrapper to build a record from,
//! and it is still a call this account's API answered, so the layer that words that refusal
//! records it itself ([`hold_refused_call`]).
//!
//! A call this emulator has not implemented answers 501 and is NOT recorded: the wrapper
//! drops it, because event history is the record of the calls an account's APIs actually
//! served.

use std::sync::Arc;

use ::serde_json::{Map, Value};
use ::service_common::audited_operation::{
    recorded_detail_of, AuditedService, AuditedTable, CallKind, RecordedAnswer, RefusedCall,
};
use ::service_common::management_events::{
    recorded_shape, ManagementEventLog, RecordedSession, ServedApiCall, WithheldFromRecord,
};
use smithy_server_runtime::{
    Operation, OperationContext, OperationRoutingTable, PreDispatchProtocol,
};

/// This service's model-derived half, routing through the AUDITED operations — the shared
/// wrapper every recording service uses, re-exported under the name this crate holds it by.
pub use ::service_common::audited_operation::AuditedOperation;

/// The `eventSource` every record of this service carries.
///
/// Model-derived, not invented here: the service shape's `aws.api#service` trait states
/// `cloudTrailEventSource: ivschat.amazonaws.com`
/// (`smithy_query(query="service_info")` — `awsService`).
pub const EVENT_SOURCE: &str = "ivschat.amazonaws.com";

/// What a record of this service carries in place of a value it withholds.
///
/// Amazon IVS writes the masked members of its CloudTrail records as three asterisks rather
/// than with the generic literal CloudTrail substitutes elsewhere
/// (`service_common::management_events::HIDDEN_SENSITIVE_VALUE`), so an issued chat token
/// appears in event history as this and the plaintext appears nowhere.
pub const RECORDED_MASK: &str = "***";

/// The members whose values the record of a call to `operation` WITHHOLDS.
///
/// Stated per operation rather than once for the service, because the same member NAME is a
/// secret on one operation and not on another: `attributes` targets the `@sensitive`
/// `ChatTokenAttributes` on `CreateChatToken` and the plain `EventAttributes` on `SendEvent`
/// (`smithy_query(query="operation", operation="CreateChatToken,SendEvent")`). Each name
/// below is a member whose target the model declares `@sensitive` on that operation — the
/// participant identity (`userId`, `UserID`), the token's own claims (`attributes`) and the
/// issued token itself (`token`, `ChatToken`) — so one walk of an input or an output
/// withholds exactly what this operation's model marks secret. The test below holds this
/// table to the model, so it cannot drift from it.
fn masked_members(operation: &str) -> &'static [&'static str] {
    match operation {
        // `userId` and `attributes` are the request's; `token` is the answer's.
        "CreateChatToken" => &["attributes", "token", "userId"],
        "DisconnectUser" => &["userId"],
        _ => &[],
    }
}

/// The members this service's model binds to the HTTP QUERY STRING, per operation.
///
/// A record reports such a member as the REQUEST carried it, and a query string carries a
/// list as repeated values of ONE parameter: a parameter that occurred once carried one
/// value, so the record holds that value rather than a one-element list. Only
/// `UntagResource.tagKeys` is bound this way in this model (`@httpQuery("tagKeys")`,
/// `smithy_query(query="operation", operation="UntagResource")`); every other member of
/// every operation travels in the body or in the URI's path.
fn query_string_members(operation: &str) -> &'static [&'static str] {
    match operation {
        "UntagResource" => &["tagKeys"],
        _ => &[],
    }
}

/// Whether the record of a call to `operation` reports it as having only REPORTED state.
///
/// MODEL-DERIVED: an operation's `@readonly` trait is the one statement of this, and it is
/// not the same as the operation's name reading like a read — this model marks `GetRoom`,
/// `ListRooms`, `ListLoggingConfigurations` and `ListTagsForResource` `@readonly` and marks
/// `GetLoggingConfiguration` with no such trait, so that call is recorded as a write. The
/// test below holds this list to the model, so it cannot drift from it.
pub(crate) fn records_read_only(operation: &str) -> bool {
    matches!(
        operation,
        "GetRoom" | "ListRooms" | "ListLoggingConfigurations" | "ListTagsForResource"
    )
}

/// The kind of call the shared table serves one operation as, from the model's own trait.
fn call_kind(operation: &str) -> CallKind {
    if records_read_only(operation) {
        CallKind::Reporting
    } else {
        CallKind::Mutating
    }
}

/// The envelope a pre-dispatch failure of one of this service's operations renders in: this
/// service speaks `restJson1` (`smithy_query(query="digest")` reports that one protocol),
/// whose errors resolve their shape from the `x-amzn-errortype` header — the same values the
/// generated per-operation shim passes, so a refusal raised ahead of a handler reads exactly
/// as it did before.
pub const JSON_ENVELOPE: PreDispatchProtocol<'static> = PreDispatchProtocol::Json {
    content_type: "application/json",
    errortype_header: true,
};

/// What this service contributes to the record of each call it serves.
///
/// Holds the shared engine — the record goes into the log that engine carries, the one
/// CloudTrail's `LookupEvents` reads — so it is generic over the engine type exactly as the
/// service is.
pub struct IvschatAudit<Eng> {
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> IvschatAudit<Eng> {
    /// Build the recorder from the shared engine.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }

    /// The account's log in that engine, or `None` for an engine that carries none.
    fn log(&self) -> Option<::engine::ServiceState<ManagementEventLog>> {
        ::service_common::on_behalf_of_calls::management_event_log(&*self.engine)
    }
}

impl<Eng: Send + Sync + 'static> AuditedService for IvschatAudit<Eng> {
    fn record(
        &self,
        call: ServedApiCall,
        answered_as: &str,
    ) -> Option<::service_common::api_call_events::DeliveredApiCall> {
        let Some(log) = self.log() else {
            // Not silent: an unrecorded call leaves no trace in event history by
            // definition, so it leaves one here instead.
            ::tracing::warn!(
                operation = call.event_name,
                "the engine carries no management-event log: the call was served unrecorded"
            );
            return None;
        };
        // The record, and the event the account's CloudTrail fans out for it while a trail
        // of the Region is logging calls of its kind; publishing it is the wrapper's. The
        // guard is BOUND rather than used as a temporary: a local is released before the
        // handle it borrows, which a temporary at the end of this block would not be.
        let mut recording = log.lock();
        recording.record_delivered(call, ::std::time::SystemTime::now(), answered_as.to_string())
    }

    fn event_source(&self) -> &'static str {
        EVENT_SOURCE
    }

    fn region(&self, ctx: &OperationContext<'_>) -> String {
        // The Region the call was served in, read off the request the way every handler of
        // this service reads it: a room is one account's in one Region, so a record belongs
        // to the Region its call was signed for.
        crate::state::request_region(ctx)
    }

    fn account_id(&self) -> String {
        ::engine::emulator_account_id().to_string()
    }

    // `resources` is the shared recorder's default: none. The pairs CloudTrail reports in an
    // event's `Resources` name a resource by ARN, and a record naming a resource nothing
    // resolved would be reported to a lookup by `ResourceName` as fact — so a record of a
    // call to this service carries the call, its parameters and its outcome, and no resource
    // list.

    fn sensitive_members(&self) -> &'static [&'static str] {
        // Not the set this service's records apply: one member name is a secret on one
        // operation only, so the walk is given the per-OPERATION set below
        // ([`Self::withheld_from`]) and this answers the names that are a secret wherever
        // they occur.
        &["token", "userId"]
    }

    fn withheld_from(&self, operation: &str) -> WithheldFromRecord<'static> {
        WithheldFromRecord {
            redacted: masked_members(operation),
            omitted: &[],
            redacted_as: Some(RECORDED_MASK),
        }
    }

    fn recorded_parameters(&self, operation: &str, rendered: Value) -> Value {
        as_the_wire_carried(operation, rendered)
    }

    fn recorded_answer(&self, answer: RecordedAnswer<'_>) -> Option<Value> {
        if let Some(refused) = answer.refused_with {
            // A failure of this service is answered in a document of four members, and what
            // the call answered is what `responseElements` reports — so a refused call
            // records the code, the text and the modelled detail the caller was answered
            // with, whichever kind of call it was.
            return Some(super::error_document::recorded_refusal(
                refused.error_code,
                refused.error_message,
                refused.detail(),
            ));
        }
        // A call whose answer carries no content at all — the two deletes, the two tag
        // mutations and `DisconnectUser`, whose output structures declare no member —
        // answered nothing to report, so the record carries no `responseElements` rather
        // than an empty document.
        answer
            .answered
            .filter(|answered| !answered.as_object().is_some_and(Map::is_empty))
    }

    fn recorded_session(&self, access_key_id: &str) -> Option<RecordedSession> {
        // The account's own session directory, so a call made with a role session is
        // recorded as that session — and as the role that issued it: the shared store the
        // minting service wrote it to.
        ::service_common::on_behalf_of_calls::session_audit_directory(&*self.engine)
            .and_then(|directory| directory.lock().session(access_key_id).cloned())
    }
}

/// `rendered` with every member of `operation` that this service's WIRE carries differently
/// from the shape reported as the wire carried it.
///
/// One rule, applied wherever it holds: a member the model binds to the query string
/// ([`query_string_members`]) is a list on the shape and repeated values of one parameter on
/// the wire, so a parameter that occurred ONCE is recorded as that one value.
fn as_the_wire_carried(operation: &str, mut rendered: Value) -> Value {
    let Some(members) = rendered.as_object_mut() else {
        return rendered;
    };
    for name in query_string_members(operation) {
        let carried_once = match members.get(*name) {
            Some(Value::Array(values)) if values.len() == 1 => values.first().cloned(),
            _ => None,
        };
        if let Some(only) = carried_once {
            members.insert((*name).to_string(), only);
        }
    }
    rendered
}

/// Hold the record of a call this service REFUSED before it reached its operation at all —
/// a member outside a modelled constraint, which the request-envelope layer words itself.
///
/// Such a call is still one an account's API answered, and event history holds the calls it
/// answered whatever each one answered. The refusal was decided from the request this
/// service READ, so the record carries the parameters that request held and the document the
/// caller was answered in, exactly as a refusal the OPERATION reached does. A request whose
/// body the codec could not read at all carried no parameters this service can report, and
/// `carried` is `None` for one.
///
/// Called as the LAST thing before the refusal is answered, with nothing awaited in between,
/// which is what the shared hand-off rests on.
pub(crate) fn hold_refused_call<Eng: Send + Sync + 'static>(
    recorder: &IvschatAudit<Eng>,
    ctx: &OperationContext<'_>,
    operation: &'static str,
    carried: Option<(&dyn ::aws_smithy_schema::serde::SerializableStruct, &::aws_smithy_schema::Schema)>,
    error_code: &str,
    refused: &crate::ops::types::ValidationException,
) {
    let withheld = recorder.withheld_from(operation);
    // The modelled members of the refusal apart from its text, rendered by the SAME shared
    // reading a refusal the operation itself answered is rendered by, so one refusal is not
    // reported two ways depending on where it was decided.
    let detail = recorded_detail_of(
        refused,
        &crate::ops::types::SCHEMA_VALIDATION_EXCEPTION,
        withheld,
    );
    ::service_common::audited_operation::hold_refused(
        recorder,
        ctx,
        RefusedCall {
            operation,
            kind: call_kind(operation),
            error_code,
            error_message: &refused.message,
            request_parameters: carried.map_or(Value::Null, |(input, schema)| {
                as_the_wire_carried(operation, recorded_shape(input, schema, withheld))
            }),
            response_elements: Some(super::error_document::recorded_refusal(
                error_code,
                &refused.message,
                detail,
            )),
        },
    );
}

/// Serve one operation of this service AUDITED, as a call of the kind the model's own
/// `@readonly` trait makes it, with the audited call served inside the response envelope
/// this service answers every request in.
///
/// The audited call stays INSIDE that envelope ([`AuditedTable::serve_behind`]), which is
/// what keeps a record reporting the operation's own input and output whatever the envelope
/// does to the rendered response — and the record itself is written by the layer the shared
/// table files every row behind, under the id the CALLER was answered under.
macro_rules! audited {
    (
        $table:expr, $engine:expr, $recorder:expr,
        $( $module:ident :: $operation:ident ),* $(,)?
    ) => {{
        $(
            {
                let for_envelope = ::std::sync::Arc::clone($recorder);
                $table.serve_behind(
                    crate::ops::$module::$operation::new(::std::sync::Arc::clone($engine)),
                    call_kind(
                        <crate::ops::$module::$operation<Eng> as Operation>::NAME,
                    ),
                    move |audited, _pre_dispatch| {
                        super::StatedEnvelope::new(audited, for_envelope)
                    },
                );
            }
        )*
    }};
}

/// Every modelled operation of this service, each constructed from the shared engine and
/// served behind the audit recorder.
///
/// EVERY one is here — the operations `smithy_query(query="list_operations")` lists: a
/// declared constraint is a property of the INPUT SHAPE and the error document, the request
/// id and the audit record are properties of SERVING the call, so a request that violates
/// the model is refused the same way whoever would have served it, and an operation
/// implemented later is auditable the moment it serves a call rather than when someone
/// remembers to add it. A stub answers 501 and the wrapper records nothing for it.
pub fn audited_table<Eng: Send + Sync + 'static>(engine: &Arc<Eng>) -> OperationRoutingTable {
    let recorder = Arc::new(IvschatAudit::new(Arc::clone(engine)));
    let mut table = AuditedTable::new(Arc::clone(&recorder), JSON_ENVELOPE);
    audited!(
        table, engine, &recorder,
        create_chat_token::CreateChatToken,
        create_logging_configuration::CreateLoggingConfiguration,
        create_room::CreateRoom,
        delete_logging_configuration::DeleteLoggingConfiguration,
        delete_message::DeleteMessage,
        delete_room::DeleteRoom,
        disconnect_user::DisconnectUser,
        get_logging_configuration::GetLoggingConfiguration,
        get_room::GetRoom,
        list_logging_configurations::ListLoggingConfigurations,
        list_rooms::ListRooms,
        list_tags_for_resource::ListTagsForResource,
        send_event::SendEvent,
        tag_resource::TagResource,
        untag_resource::UntagResource,
        update_logging_configuration::UpdateLoggingConfiguration,
        update_room::UpdateRoom,
    );
    table.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This service's Smithy model, as it ships beside this crate. Read at test time rather
    /// than embedded: no non-test build needs it.
    const MODEL_PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/smithy-model/com-amazonaws-ivschat-amazoninteractivevideoservicechat.json"
    );

    /// The trait the model marks an operation that only REPORTS state with.
    const READONLY_TRAIT: &str = "smithy.api#readonly";

    /// The trait the model marks a shape whose values are secret with.
    const SENSITIVE_TRAIT: &str = "smithy.api#sensitive";

    /// The trait the model binds an input member to the URI's query string with.
    const QUERY_TRAIT: &str = "smithy.api#httpQuery";

    /// This service's model as a document.
    fn model() -> ::serde_json::Value {
        let model = std::fs::read_to_string(MODEL_PATH)
            .expect("the model that generated this crate ships beside it");
        ::serde_json::from_str(&model).expect("the model that generated this crate is JSON")
    }

    /// Every operation the model binds, as `(name, shape)`.
    fn operations(model: &::serde_json::Value) -> Vec<(String, ::serde_json::Value)> {
        let shapes = model["shapes"]
            .as_object()
            .expect("a Smithy model declares shapes");
        let operations: Vec<(String, ::serde_json::Value)> = shapes
            .iter()
            .filter(|(_, shape)| shape["type"] == "operation")
            .filter_map(|(id, shape)| {
                Some((id.rsplit('#').next()?.to_string(), shape.clone()))
            })
            .collect();
        assert!(
            !operations.is_empty(),
            "the model binds operations; found none in {MODEL_PATH}"
        );
        operations
    }

    /// Every member of `shape_id`'s structure whose TARGET the model declares `@sensitive`,
    /// as the record names it (the modelled name, which this model already spells
    /// lower-first-letter).
    fn sensitive_members_of(model: &::serde_json::Value, shape_id: &str) -> Vec<String> {
        let shapes = &model["shapes"];
        let Some(shape) = shapes.get(shape_id) else {
            return Vec::new();
        };
        let Some(members) = shape["members"].as_object() else {
            return Vec::new();
        };
        members
            .iter()
            .filter(|(_, member)| {
                let sensitive_member = member["traits"].get(SENSITIVE_TRAIT).is_some();
                let target = member["target"].as_str().unwrap_or_default();
                let sensitive_target = shapes
                    .get(target)
                    .is_some_and(|target| target["traits"].get(SENSITIVE_TRAIT).is_some());
                sensitive_member || sensitive_target
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// RULE held to the model over the WHOLE surface: a call is recorded as having only
    /// reported state exactly when the model marks its operation `@readonly`.
    ///
    /// The names come from the model rather than from a second hand-written list, so an
    /// operation whose trait says one thing and this recorder another fails here — which is
    /// the one way the two could drift, since neither the request nor the response says
    /// whether a call changed anything.
    #[test]
    fn the_recorded_read_only_flag_is_the_models_own_trait() {
        for (operation, shape) in operations(&model()) {
            let modelled = shape["traits"].get(READONLY_TRAIT).is_some();
            assert_eq!(
                records_read_only(&operation),
                modelled,
                "case {operation}: expected readOnly {modelled} from the model's own \
                 {READONLY_TRAIT} trait, got {}",
                records_read_only(&operation)
            );
        }
    }

    /// RULE held to the model over the WHOLE surface: the members a record of an operation
    /// withholds are exactly the members of that operation's input and output whose target
    /// the model declares `@sensitive`.
    ///
    /// Read off the model's own shapes, so a member the model marks secret and this table
    /// does not — or one this table withholds that the model does not mark — fails here
    /// rather than reaching a record.
    #[test]
    fn the_withheld_members_are_the_models_own_sensitive_members() {
        let model = model();
        for (operation, shape) in operations(&model) {
            let mut modelled: Vec<String> = ["input", "output"]
                .iter()
                .filter_map(|half| shape[half]["target"].as_str())
                .flat_map(|shape_id| sensitive_members_of(&model, shape_id))
                .collect();
            modelled.sort();
            modelled.dedup();
            let withheld: Vec<String> = masked_members(&operation)
                .iter()
                .map(|name| (*name).to_string())
                .collect();
            assert_eq!(
                withheld, modelled,
                "case {operation}: expected exactly the members whose target carries \
                 {SENSITIVE_TRAIT}, got {withheld:?}"
            );
        }
    }

    /// A withheld value reaches a record as this service's mask, wherever the shape holds
    /// it: `CreateChatToken` withholds a string member, a map member and the answer's token,
    /// and the plaintext of none of them is in the document.
    #[test]
    fn a_withheld_value_is_recorded_behind_this_services_mask() {
        let recorder = IvschatAudit::new(Arc::new(::engine::InMemoryEngine::new()));
        let withheld = recorder.withheld_from("CreateChatToken");
        let rows: Vec<(&str, Value)> = vec![
            (
                "the request's user id and attributes",
                recorded_shape(
                    &crate::ops::types::CreateChatTokenInput {
                        room_identifier: "arn:aws:ivschat:us-east-1:000000000000:room/abc"
                            .to_string(),
                        user_id: "audit-member".to_string(),
                        capabilities: Some(vec!["SEND_MESSAGE".to_string()]),
                        session_duration_in_minutes: Some(180),
                        attributes: Some(
                            [("sig".to_string(), "secret-attribute".to_string())]
                                .into_iter()
                                .collect(),
                        ),
                    },
                    crate::ops::types::CREATE_CHAT_TOKEN_INPUT_SCHEMA,
                    withheld,
                ),
            ),
            (
                "the answer's token",
                recorded_shape(
                    &crate::ops::types::CreateChatTokenOutput {
                        token: Some("secret-token-value".to_string()),
                        token_expiration_time: None,
                        session_expiration_time: None,
                    },
                    crate::ops::types::CREATE_CHAT_TOKEN_OUTPUT_SCHEMA,
                    withheld,
                ),
            ),
        ];
        for (case, document) in rows {
            let rendered = document.to_string();
            for secret in ["audit-member", "secret-attribute", "secret-token-value"] {
                assert!(
                    !rendered.contains(secret),
                    "case {case}: no withheld value may reach a record, got {rendered}"
                );
            }
            assert!(
                rendered.contains(RECORDED_MASK),
                "case {case}: a withheld member is recorded behind {RECORDED_MASK:?}, got \
                 {rendered}"
            );
            // Every member that is NOT withheld is recorded as the call carried it.
            assert!(
                rendered.contains("room/abc")
                    || rendered.contains("tokenExpirationTime")
                    || case == "the answer's token",
                "case {case}: every other member is recorded as carried, got {rendered}"
            );
        }
    }

    /// RULE held to the model over the WHOLE surface: the members a record reports as the
    /// WIRE carried them are exactly the members the model binds to the query string.
    ///
    /// Read off the model's own members, so a second query-bound member a model refresh
    /// brings fails here rather than being recorded as a list the wire never carried.
    #[test]
    fn the_wire_carried_members_are_the_models_own_query_bindings() {
        let model = model();
        for (operation, shape) in operations(&model) {
            let mut modelled: Vec<String> = shape["input"]["target"]
                .as_str()
                .and_then(|shape_id| model["shapes"].get(shape_id).cloned())
                .and_then(|input| input["members"].as_object().cloned())
                .map(|members| {
                    members
                        .iter()
                        .filter(|(_, member)| member["traits"].get(QUERY_TRAIT).is_some())
                        .map(|(name, _)| name.clone())
                        .collect()
                })
                .unwrap_or_default();
            modelled.sort();
            let bound: Vec<String> = query_string_members(&operation)
                .iter()
                .map(|name| (*name).to_string())
                .collect();
            assert_eq!(
                bound, modelled,
                "case {operation}: expected exactly the members carrying {QUERY_TRAIT}, got \
                 {bound:?}"
            );
        }
    }

    /// The one member of this model the wire carries differently from its shape: a query
    /// parameter that occurred once is one value, and one that occurred twice is both.
    #[test]
    fn a_query_bound_member_is_recorded_as_the_query_carried_it() {
        let rows: Vec<(&str, &str, Value, Value)> = vec![
            (
                "one key",
                "UntagResource",
                ::serde_json::json!({"resourceArn": "arn", "tagKeys": ["stage"]}),
                ::serde_json::json!({"resourceArn": "arn", "tagKeys": "stage"}),
            ),
            (
                "two keys",
                "UntagResource",
                ::serde_json::json!({"resourceArn": "arn", "tagKeys": ["stage", "team"]}),
                ::serde_json::json!({"resourceArn": "arn", "tagKeys": ["stage", "team"]}),
            ),
            (
                "no key at all",
                "UntagResource",
                ::serde_json::json!({"resourceArn": "arn", "tagKeys": []}),
                ::serde_json::json!({"resourceArn": "arn", "tagKeys": []}),
            ),
            (
                "a one-element list of an operation that binds no query member",
                "CreateRoom",
                ::serde_json::json!({"loggingConfigurationIdentifiers": ["arn"]}),
                ::serde_json::json!({"loggingConfigurationIdentifiers": ["arn"]}),
            ),
        ];
        for (case, operation, rendered, expected) in rows {
            let actual = as_the_wire_carried(operation, rendered.clone());
            assert_eq!(
                actual, expected,
                "case {case}: expected {expected}, got {actual}"
            );
        }
    }
}
