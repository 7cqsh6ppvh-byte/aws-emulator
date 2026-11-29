// SPDX-License-Identifier: CC0-1.0

//! @op BatchPutPropertyValues
//! WRITES values into the time series of the properties the request's entries
//! name: "sets values for multiple time series properties". The whole request is
//! refused for an unknown workspace with the `ResourceNotFoundException` the
//! operation models.
//!
//! Every entry's `entityPropertyReference` is RESOLVED before anything is
//! written, in two passes over the whole batch — what the references NAME first,
//! then whether what they resolved to is writable — and a reference this service
//! cannot write through refuses the WHOLE request rather than coming back as a
//! per-entry result: an `entityId` the workspace does not hold is the modelled
//! `ResourceNotFoundException` (HTTP 404), while a reference that resolves to no
//! writable property is the modelled `ValidationException` (HTTP 400) — a
//! component the entity does not have
//! ([`crate::state::component_not_found_message`]), a property the component does
//! not have, a property whose component type declares no WRITE CONNECTOR
//! ([`crate::state::component_type_has_data_writer`]: the values of a component
//! type's properties are set through that connector, so a type declaring none has
//! no way to accept a write), or a property that is not a TIME SERIES property
//! ([`crate::state::property_is_time_series`]). Nothing of such a request is
//! applied.
//!
//! A reference names its component by `entityId` with `componentName` or
//! `componentPath`, or by the `externalIdProperty` that names the component by
//! its external id.
//!
//! An entry whose property is stored EXTERNALLY — `isStoredExternally`, "the
//! property is stored externally" — is not this service's to record: its values
//! live outside, so the write is DELEGATED to the component type's `dataWriter`
//! connector ([`crate::state::data_connector_lambda`]) and that Lambda's verdict
//! is what the entry comes to. The connector answers one error per entry it
//! REFUSED, carrying its own `errorCode` and `errorMessage`
//! ([`crate::state::connector_refusals`]), and each of them is relayed as an
//! `ErrorEntry` against the request entry it refused — so a batch every entry of
//! which the connector refused is still answered HTTP 200, with one
//! `BatchPutPropertyError` per refused entry, and only what the connector
//! ACCEPTED is recorded. A connector that could not be invoked, failed or did not
//! answer in time refuses nothing of its own, so each entry it was to serve
//! comes back as that failure: this operation models no connector error of its
//! own, and an entry nothing wrote is not one to report as written.
//!
//! `errorEntries` carries that verdict, and what goes wrong with ONE entry's
//! VALUES once its reference has resolved — a value of another data type than
//! the property's, a value carrying no instant, an instant that is no ISO 8601
//! DateTime, an entry carrying no values at all — so a batch mixing such an entry
//! with servable ones is PARTIALLY applied, one `BatchPutPropertyError` per
//! failed entry carrying the entry itself.
//!
//! That member is a report of the failures there ARE: it holds exactly one entry
//! per failed entry, and so is the present, EMPTY list on a batch every entry of
//! which was stored. The modelled minimum of one element is what every entry the
//! list DOES carry satisfies — each holding one `BatchPutPropertyError`, itself
//! inside `Errors`' own minimum of one — and a batch nothing failed in cannot
//! reach that minimum without reporting an error against an entry that earned
//! none, which would tell a caller a value it sent was refused when it was
//! written.
//!
//! A value is stored under the instant it was written FOR — `time`, else the
//! deprecated `timestamp` — so the series is in time order however it was
//! written and a second value for one instant replaces the first.
//! `GetPropertyValueHistory` reads it back.
//!
//! ## Shape of an operation
//!
//! Each operation is a struct that owns the shared engine and implements
//! [`smithy_server_runtime::Operation`]. The framework constructs one per service via
//! `BatchPutPropertyValues::new(engine)` and drives it through the centralized request walk:
//! deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read and write it through the guard it hands back:
//!
//! ```ignore
//!     let state = crate::state::service_state(&*self.engine)
//!         .ok_or(/* a modelled server error */)?;
//!     state.lock().your_field = /* ... */;
//! ```
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! @generated by the emulator core scaffold op-stub generator.
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `BatchPutPropertyValues`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-iottwinmaker-awsiottwinmaker/smithy-model/com-amazonaws-iottwinmaker-awsiottwinmaker.json")
//! ```
//!
//! Sets values for multiple time series properties.
//!
//! ## Input
//!
//! * `entries` (Entries, len 1..10) **required** — An object that maps strings to the
//!   property value entries to set. Each string in the mapping must be unique to this object.
//! * `workspaceId` (Id, len 1..128, pattern ^[a-zA-Z_0-9][a-zA-Z_\-0-9]*[a-zA-Z0-9]+$)
//!   **required** — The ID of the workspace that contains the properties to set.
//!
//! ## Output
//!
//! * `errorEntries` (ErrorEntries, len 1..10) **required** — Entries that caused errors in
//!   the batch put operation.
//!
//! ## Errors
//!
//! * `InternalServerException` (HTTP 500) — An unexpected error has occurred.
//! * `ResourceNotFoundException` (HTTP 404) — The resource wasn't found.
//! * `ThrottlingException` (HTTP 429) — The rate exceeds the limit.
//! * `ValidationException` (HTTP 400) — Failed

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `BatchPutPropertyValuesError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-iottwinmaker-awsiottwinmaker.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `BatchPutPropertyValuesError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.iottwinmaker#BatchPutPropertyValues")]
#[derive(Debug)]
pub enum BatchPutPropertyValuesErrorModeled {
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::batch_put_property_values::BatchPutPropertyValuesError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type BatchPutPropertyValuesError = crate::scaffolded::Scaffolded<BatchPutPropertyValuesErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<BatchPutPropertyValuesErrorModeled> for BatchPutPropertyValuesError {
    fn from(modeled: BatchPutPropertyValuesErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `BatchPutPropertyValues` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct BatchPutPropertyValues<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> BatchPutPropertyValues<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for BatchPutPropertyValues<Eng>
{
    type Input = BatchPutPropertyValuesInput;
    type Output = BatchPutPropertyValuesOutput;
    type Error = BatchPutPropertyValuesError;

    const NAME: &'static str = "BatchPutPropertyValues";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::BATCH_PUT_PROPERTY_VALUES_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::BATCH_PUT_PROPERTY_VALUES_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // Every call is recorded, successful or refused: this one writes tenant
        // state, and how many entries it carried is what a later read of the
        // log is about.
        ::tracing::info!(
            operation = "BatchPutPropertyValues",
            workspace_id = %input.workspace_id,
            entries = input.entries.len(),
            "serving a request"
        );
        // The Region this request is signed for picks the store it writes to: a
        // workspace created through another Region's endpoint is not in it, so
        // it holds no property to write to.
        let region = crate::state::request_region(ctx.parts());

        let state = crate::state::service_state(&*self.engine).ok_or_else(|| {
            BatchPutPropertyValuesErrorModeled::InternalServerException(InternalServerException {
                message: Some("the iottwinmaker store is unavailable".to_string()),
            })
        })?;

        // What the request comes to is decided in three steps: everything the
        // store decides is settled under its LOCK, the connector hop is made
        // with the lock RELEASED (a Lambda invocation is not work to hold the
        // store through), and what the connector accepted is applied under the
        // lock again.
        let (mut reported, mut planned, delegated) = {
            let mut state = state.lock();
            let state = state.region_mut(&region);
            let Some(workspace) = state.workspaces.get(&input.workspace_id) else {
                return Err(not_found(crate::state::workspace_not_found_message(
                    &input.workspace_id,
                )));
            };

            // Resolved against the workspace as it stands, BEFORE anything is
            // written: every entry is judged against the same state, so the
            // order the entries arrive in cannot decide which of them are
            // servable. The whole batch is at most `Entries`' modelled ten
            // entries of at most ten values each.
            //
            // A reference this service cannot write through refuses the WHOLE
            // request — the modelled 404 for an entity the workspace does not
            // hold, the modelled 400 for a reference that resolves to no
            // writable property — so a caller is never told its values were
            // accepted when none of them could be.
            //
            // In TWO passes over the whole batch, outside in: what the
            // reference NAMES is resolved for every entry first, and only then
            // is what it resolved to judged writable — so a batch carrying both
            // an unresolvable reference and a resolvable one addressing an
            // unwritable property is refused for the reference, whichever order
            // the entries arrive in.
            let mut resolved = Vec::with_capacity(input.entries.len());
            for entry in &input.entries {
                resolved.push(resolve_reference(workspace, &input.workspace_id, entry)?);
            }
            for resolved in &resolved {
                writable(workspace, &input.workspace_id, resolved)?;
            }

            // What is wrong with one entry's VALUES, on the other hand, is that
            // entry's own failure: the entries whose values can be recorded are
            // applied and the rest come back in `errorEntries`.
            let mut planned: Vec<(usize, Plan)> = Vec::new();
            let mut delegated: Vec<Delegated> = Vec::new();
            let mut reported: Vec<(usize, BatchPutPropertyErrorEntry)> = Vec::new();
            for (position, (entry, resolved)) in input.entries.iter().zip(resolved).enumerate() {
                // Whose write this is — this service's own series, or the
                // component type's write connector — is decided before the
                // values are planned, because the plan consumes what decides
                // it.
                let writer = write_connector(workspace, &resolved);
                match plan_values(resolved, entry) {
                    Ok(plan) => match writer {
                        Some(writer) => delegated.push(Delegated {
                            position,
                            writer,
                            plan,
                        }),
                        None => planned.push((position, plan)),
                    },
                    Err(error) => {
                        reported.push((position, entry_error(entry, error.code, error.message)))
                    }
                }
            }
            (reported, planned, delegated)
        };

        // The connector hop, one invocation per write connector the batch
        // reaches: the connector takes a BATCH of entries, so the entries one
        // connector serves are handed to it together.
        for (lambda_arn, positions) in connector_batches(&delegated) {
            let entries: Vec<&Delegated> = positions
                .iter()
                .filter_map(|position| delegated.iter().find(|one| one.position == *position))
                .collect();
            let sent: Vec<::serde_json::Value> = entries
                .iter()
                .enumerate()
                .map(|(sent_at, one)| {
                    crate::state::writer_entry_json(sent_at, &input.entries[one.position])
                })
                .collect();
            let payload = ::serde_json::json!({
                "workspaceId": input.workspace_id,
                "properties":
                    crate::state::connector_properties_json(&written_definitions(&entries)),
                "entries": sent,
            });
            let answered = crate::state::invoke_data_connector(
                ctx,
                crate::state::DATA_WRITER_FUNCTION,
                &lambda_arn,
                &payload,
            )
            .await;
            let answered = match answered {
                Ok(answered) => answered,
                // The connector served no verdict, so none of the entries it
                // was to write was written: each of them is reported as the
                // failure it is rather than left to look accepted.
                Err(failure) => {
                    ::tracing::warn!(
                        operation = "BatchPutPropertyValues",
                        connector = %lambda_arn,
                        reason = %failure.reason,
                        "the dataWriter connector served no verdict"
                    );
                    for one in &entries {
                        reported.push((
                            one.position,
                            entry_error(
                                &input.entries[one.position],
                                connector_error_code(&failure),
                                failure.reason.clone(),
                            ),
                        ));
                    }
                    continue;
                }
            };
            let mut refused: ::std::collections::BTreeSet<usize> =
                ::std::collections::BTreeSet::new();
            for refusal in crate::state::connector_refusals(&answered, &sent) {
                let named = refusal.position.and_then(|sent_at| entries.get(sent_at));
                let Some(entry) = named else {
                    // A refusal naming no entry of this request is still the
                    // connector's own, so it is relayed against the entry the
                    // connector itself named rather than dropped.
                    match crate::state::property_value_entry_of(&refusal.entry) {
                        Some(entry) => reported.push((
                            input.entries.len(),
                            entry_error(&entry, &refusal.error_code, refusal.error_message),
                        )),
                        None => ::tracing::warn!(
                            operation = "BatchPutPropertyValues",
                            connector = %lambda_arn,
                            error_code = %refusal.error_code,
                            "the dataWriter connector refused an entry naming no property"
                        ),
                    }
                    continue;
                };
                refused.insert(entry.position);
                reported.push((
                    entry.position,
                    entry_error(
                        &input.entries[entry.position],
                        &refusal.error_code,
                        refusal.error_message,
                    ),
                ));
            }
            // Everything the connector did not refuse it accepted, so those
            // entries are recorded like any other.
            for one in &entries {
                if !refused.contains(&one.position) {
                    planned.push((one.position, one.plan.clone()));
                }
            }
        }

        // Applied in the order the entries arrived, so a batch writing the same
        // instant of one property twice leaves the LATER entry's value, and
        // under the lock again — the workspace may have moved while a connector
        // was answering, which [`apply`] reports rather than panics on.
        planned.sort_by_key(|(position, _)| *position);
        {
            let mut state = state.lock();
            let state = state.region_mut(&region);
            let Some(workspace) = state.workspaces.get_mut(&input.workspace_id) else {
                return Err(not_found(crate::state::workspace_not_found_message(
                    &input.workspace_id,
                )));
            };
            for (_, plan) in planned {
                apply(workspace, plan);
            }
        }

        // One report per failed entry, in the order the entries arrived.
        reported.sort_by_key(|(position, _)| *position);
        Ok(BatchPutPropertyValuesOutput {
            error_entries: reported.into_iter().map(|(_, error)| error).collect(),
        })
    }
}

/// One entry the component type's write connector serves: where it sits in the
/// request, the connector that serves it, and what it would record once the
/// connector has accepted it.
struct Delegated {
    position: usize,
    writer: Writer,
    plan: Plan,
}

/// The write connector one entry is served by: the Lambda function to invoke,
/// and the definition of the property the entry writes, which the connector is
/// handed beside the entry.
struct Writer {
    lambda_arn: String,
    property_name: String,
    definition: crate::ops::types::PropertyDefinitionRequest,
}

/// The write connector that serves one resolved entry, or `None` for an entry
/// this service records itself.
///
/// A property is the connector's to write exactly when its definition says its
/// values are stored OUTSIDE this service
/// ([`crate::state::property_is_stored_externally`]) and the component type
/// declares a Lambda `dataWriter` for them: the values of such a property are
/// set THROUGH that connector, so this service has nothing to record for it
/// until the connector has taken them.
fn write_connector(workspace: &crate::state::Workspace, resolved: &Resolved) -> Option<Writer> {
    let definition = resolved.definition.clone()?;
    if !crate::state::property_is_stored_externally(&definition) {
        return None;
    }
    let lambda_arn = crate::state::data_connector_lambda(
        workspace,
        resolved.component_type_id.as_deref(),
        &[crate::state::DATA_WRITER_FUNCTION],
    )
    .map(|(_, lambda_arn)| lambda_arn)?;
    Some(Writer {
        lambda_arn,
        property_name: resolved.property_name.clone(),
        definition,
    })
}

/// The entries of the batch grouped by the write connector that serves them, in
/// connector-ARN order and request order within one connector — so which
/// invocation carries which entries does not depend on map iteration order.
fn connector_batches(delegated: &[Delegated]) -> ::std::collections::BTreeMap<String, Vec<usize>> {
    let mut batches: ::std::collections::BTreeMap<String, Vec<usize>> =
        ::std::collections::BTreeMap::new();
    for one in delegated {
        batches
            .entry(one.writer.lambda_arn.clone())
            .or_default()
            .push(one.position);
    }
    batches
}

/// The definitions of the properties one connector invocation is about, keyed by
/// property name.
fn written_definitions(
    entries: &[&Delegated],
) -> ::std::collections::BTreeMap<String, crate::ops::types::PropertyDefinitionRequest> {
    entries
        .iter()
        .map(|one| {
            (
                one.writer.property_name.clone(),
                one.writer.definition.clone(),
            )
        })
        .collect()
}

/// The `errorCode` an entry carries when the connector that was to write it
/// served no verdict: the name of the modelled failure the read-side data-plane
/// operations declare for exactly that — a connector that failed, or one that
/// did not answer in time — reported per entry because this operation declares
/// neither and an entry nothing wrote is that entry's own failure.
fn connector_error_code(failure: &crate::state::ConnectorFailure) -> &'static str {
    match failure.timed_out {
        true => "ConnectorTimeoutException",
        false => "ConnectorFailureException",
    }
}

/// One reported error against `entry`, with the reason brought within the bound
/// the member it travels on admits ([`ENTRY_ERROR_MESSAGE_MAX_CHARS`]).
fn entry_error(
    entry: &PropertyValueEntry,
    error_code: &str,
    error_message: String,
) -> BatchPutPropertyErrorEntry {
    BatchPutPropertyErrorEntry {
        errors: vec![BatchPutPropertyError {
            error_code: error_code.to_string(),
            error_message: crate::state::clamped_message(
                error_message,
                ENTRY_ERROR_MESSAGE_MAX_CHARS,
            ),
            // The entry itself, so a caller matching errors to what it sent does
            // not have to count positions.
            entry: entry.clone(),
        }],
    }
}

/// Answer that something the request named does not exist. The operation models
/// `ResourceNotFoundException` itself, so the refusal is the modelled shape
/// rather than the scaffold wrapper's.
fn not_found(message: String) -> BatchPutPropertyValuesError {
    BatchPutPropertyValuesErrorModeled::ResourceNotFoundException(ResourceNotFoundException {
        message: Some(crate::state::clamped_message(
            message,
            crate::state::ERROR_MESSAGE_MAX_CHARS,
        )),
    })
    .into()
}

/// Answer that the request cannot be served as it stands: the modelled
/// `ValidationException` this operation declares for a bad request.
fn invalid(message: String) -> BatchPutPropertyValuesError {
    BatchPutPropertyValuesErrorModeled::ValidationException(ValidationException {
        message: Some(crate::state::clamped_message(
            message,
            crate::state::ERROR_MESSAGE_MAX_CHARS,
        )),
    })
    .into()
}

/// The `errorCode` an entry error carries when ONE entry's values are not ones
/// this service can record: a value of another data type than the property's, a
/// value carrying no instant, an instant that is no ISO 8601 DateTime, an entry
/// carrying no values at all.
///
/// `errorCode` is modelled as a plain string, so this is not read off the model:
/// it is the name of the failure the operation models at the REQUEST level for a
/// request it cannot serve (`ValidationException`, HTTP 400), reported per entry
/// because one entry's values being unrecordable leaves the others servable.
const ERROR_CODE_VALIDATION: &str = "ValidationException";

/// The greatest number of characters `BatchPutPropertyError$errorMessage`
/// admits: `@length(1..256)`, from
/// `smithy_query(query="shape", shape="BatchPutPropertyError")`. It is NARROWER
/// than the identifiers a per-entry reason names — `EntityPropertyReference`
/// bounds `propertyName` at 256 characters and `componentPath` at 2048 — so the
/// reason is clamped to it ([`crate::state::clamped_message`]) as the error is
/// built, rather than reported past the bound of the member it travels on.
const ENTRY_ERROR_MESSAGE_MAX_CHARS: usize = 256;

/// Why ONE entry's values cannot be recorded: the `errorCode` and `errorMessage`
/// its reported error carries.
struct EntryError {
    code: &'static str,
    message: String,
}

/// An entry whose values this service cannot record.
fn invalid_entry(message: String) -> EntryError {
    EntryError {
        code: ERROR_CODE_VALIDATION,
        message: crate::state::clamped_message(message, ENTRY_ERROR_MESSAGE_MAX_CHARS),
    }
}

/// What one entry writes, where: the keys the store holds the addressed
/// property under, and the values to record in its series.
#[derive(Clone)]
struct Plan {
    entity_id: String,
    component_name: String,
    /// The key of the composite component inside that component, for an entry
    /// addressing a property of one; `None` for a top-level component.
    composite_path: Option<String>,
    property_name: String,
    /// The values to store, each with the instant it is written for.
    values: Vec<(i128, crate::state::TimeSeriesValue)>,
}

/// The component an `EntityPropertyReference` addresses, as the store holds it:
/// the keys to reach it by, and what resolving a property of it needs.
struct Addressed<'a> {
    entity_id: String,
    component_name: String,
    composite_path: Option<String>,
    component_type_id: Option<&'a str>,
    properties: &'a ::std::collections::BTreeMap<String, crate::state::PropertyRecord>,
}

/// One entry's reference, RESOLVED against the workspace: the keys the write
/// lands under and the definition that gives the property its meaning. Owned, so
/// the batch is resolved against the workspace before any of it is applied to
/// it.
struct Resolved {
    entity_id: String,
    component_name: String,
    composite_path: Option<String>,
    /// The component type the addressed component instantiates, `None` for a
    /// component that instantiates none.
    component_type_id: Option<String>,
    property_name: String,
    /// The definition the property's values are judged against, absent for a
    /// property the component carries without one declaring it.
    definition: Option<crate::ops::types::PropertyDefinitionRequest>,
}

/// Resolve what one entry's reference NAMES against the workspace, or refuse the
/// whole request: the entity, the component on it and the property of that
/// component.
///
/// Nothing here mutates: the reference resolves or the request is refused, and
/// the whole batch is resolved before any of it is applied.
fn resolve_reference(
    workspace: &crate::state::Workspace,
    workspace_id: &str,
    entry: &PropertyValueEntry,
) -> Result<Resolved, BatchPutPropertyValuesError> {
    let reference = &entry.entity_property_reference;
    let property_name = reference.property_name.as_str();
    let addressed = address(workspace, workspace_id, reference)?;

    // The definition that gives the property its meaning: the component's own,
    // else the one it inherits from the component type it instantiates. A
    // property neither declares nor carries anything is none of the
    // component's.
    let definition = workspace.effective_property_definition(
        addressed.component_type_id,
        addressed.properties,
        property_name,
    );
    if definition.is_none() && !addressed.properties.contains_key(property_name) {
        return Err(invalid(format!(
            "Property {property_name} is not a property of component {} of Entity {} in \
             workspace {workspace_id}.",
            addressed.component_name, addressed.entity_id
        )));
    }

    Ok(Resolved {
        entity_id: addressed.entity_id,
        component_name: addressed.component_name,
        composite_path: addressed.composite_path,
        component_type_id: addressed.component_type_id.map(str::to_string),
        property_name: property_name.to_string(),
        definition,
    })
}

/// Judge the property one entry resolved to WRITABLE, or refuse the whole
/// request.
///
/// Both halves answer the same question — is there anything here a value can be
/// written to? — so both are refused at the REQUEST level, where the write
/// connector's absence is established to be refused: a reference that resolves
/// to a property this data plane sets no value of is as unwritable as one whose
/// component type has no writer, and the alternative would leave one reference
/// class answered 200 with a partial result and the other 400. The connector is
/// tested FIRST because a component type with no writer accepts no write at all,
/// whatever its property declares — which is the order a type declaring neither
/// a writer nor the time-series mark is refused in.
fn writable(
    workspace: &crate::state::Workspace,
    workspace_id: &str,
    resolved: &Resolved,
) -> Result<(), BatchPutPropertyValuesError> {
    // The values of a component type's properties are SET THROUGH its write
    // connector, so a component whose type declares none — its own or an
    // inherited one — has no way to accept a write at all, whatever the
    // property it names is declared as.
    if !crate::state::component_type_has_data_writer(workspace, resolved.component_type_id.as_deref())
    {
        return Err(invalid(crate::state::missing_data_writer_message(
            workspace_id,
            &resolved.entity_id,
            &resolved.component_name,
            &resolved.property_name,
        )));
    }
    // A property whose definition is not `isTimeSeries` is not one this data
    // plane sets values for.
    if !crate::state::property_is_time_series(resolved.definition.as_ref()) {
        return Err(invalid(crate::state::property_not_time_series_message(
            &resolved.property_name,
        )));
    }
    Ok(())
}

/// The values one resolved entry records, or why they are not values this
/// service can record.
fn plan_values(resolved: Resolved, entry: &PropertyValueEntry) -> Result<Plan, EntryError> {
    let Resolved {
        entity_id,
        component_name,
        composite_path,
        component_type_id: _,
        property_name,
        definition,
    } = resolved;

    let requested = entry.property_values.as_deref().unwrap_or_default();
    if requested.is_empty() {
        return Err(invalid_entry(format!(
            "The entry for property {property_name} carries no propertyValues to set."
        )));
    }
    // The component the property belongs to, as a reference names it: the
    // component's name, or the `componentPath` a composite component is
    // addressed by, which is that name and the path below it.
    let addressed = match &composite_path {
        None => component_name.clone(),
        Some(composite_path) => format!(
            "{component_name}{}{composite_path}",
            crate::state::COMPONENT_PATH_SEPARATOR
        ),
    };
    let mut values = Vec::with_capacity(requested.len());
    for value in requested {
        if let Some(violation) = crate::state::data_value_type_violation(
            &property_name,
            &addressed,
            definition.as_ref(),
            &value.value,
        ) {
            return Err(invalid_entry(violation));
        }
        values.push(instant_and_value(&property_name, value)?);
    }

    Ok(Plan {
        entity_id,
        component_name,
        composite_path,
        property_name,
        values,
    })
}

/// The instant one `PropertyValue` is written FOR, with the value to store
/// under it.
///
/// `time` is "the ISO8601 DateTime of a value for a time series property";
/// `timestamp` is the deprecated member that carried the same instant before
/// it ("use time instead"), so it is read where a caller still sends it and
/// the instant it names is rendered as the `time` a read reports. A value
/// carrying neither names no moment in the series, so there is nowhere to put
/// it.
fn instant_and_value(
    property_name: &str,
    value: &PropertyValue,
) -> Result<(i128, crate::state::TimeSeriesValue), EntryError> {
    if let Some(time) = value.time.as_deref() {
        let at = crate::state::instant_of_time(time).ok_or_else(|| {
            invalid_entry(format!(
                "The time {time} of a value of property {property_name} is not an ISO8601 \
                 DateTime."
            ))
        })?;
        return Ok((
            at,
            crate::state::TimeSeriesValue {
                value: value.value.clone(),
                time: time.to_string(),
            },
        ));
    }
    if let Some(timestamp) = value.timestamp.as_ref() {
        let at = crate::state::instant_of_timestamp(timestamp);
        let time = crate::state::time_of_instant(at).ok_or_else(|| {
            invalid_entry(format!(
                "The timestamp of a value of property {property_name} is not an instant this \
                 service can record."
            ))
        })?;
        return Ok((
            at,
            crate::state::TimeSeriesValue {
                value: value.value.clone(),
                time,
            },
        ));
    }
    Err(invalid_entry(format!(
        "A value of property {property_name} carries neither time nor timestamp."
    )))
}

/// The component the reference addresses, resolved against stored state.
///
/// `entityId` with `componentName` names one of the entity's components, and
/// with `componentPath` the component that path leads to — the top-level
/// component for a path of one segment, the composite component stored under
/// the rest of it for a longer one. A reference carrying neither, and only an
/// `externalIdProperty`, names the component by "the primary key of an external
/// storage system", which is resolved against the external ids the workspace's
/// components carry ([`crate::state::Workspace::component_external_ids`] is the
/// same reading of which property is one).
fn address<'a>(
    workspace: &'a crate::state::Workspace,
    workspace_id: &str,
    reference: &EntityPropertyReference,
) -> Result<Addressed<'a>, BatchPutPropertyValuesError> {
    if let Some(entity_id) = reference.entity_id.as_deref() {
        let Some(entity) = workspace.entities.get(entity_id) else {
            return Err(not_found(crate::state::entity_not_found_message(
                workspace_id,
                entity_id,
            )));
        };
        return match (
            reference.component_path.as_deref(),
            reference.component_name.as_deref(),
        ) {
            (Some(component_path), _) => at_path(entity, component_path).ok_or_else(|| {
                invalid(crate::state::component_not_found_message(
                    workspace_id,
                    entity_id,
                    component_path,
                ))
            }),
            (None, Some(component_name)) => entity
                .components
                .get(component_name)
                .map(|component| of_component(entity, component))
                .ok_or_else(|| {
                    invalid(crate::state::component_not_found_message(
                        workspace_id,
                        entity_id,
                        component_name,
                    ))
                }),
            // A property belongs to a component, so an entity alone addresses
            // none of them.
            (None, None) => Err(invalid(format!(
                "The reference to entity {entity_id} names neither componentName nor \
                 componentPath, so it addresses no component."
            ))),
        };
    }

    let external_ids = reference
        .external_id_property
        .as_ref()
        .filter(|external_ids| !external_ids.is_empty())
        .ok_or_else(|| {
            invalid(
                "The reference names neither entityId nor externalIdProperty, so it addresses \
                 no property."
                    .to_string(),
            )
        })?;
    let mut matched = by_external_id(workspace, external_ids);
    match matched.len() {
        1 => Ok(matched.remove(0)),
        0 => Err(not_found(format!(
            "No component in workspace {workspace_id} carries the external id the reference \
             names."
        ))),
        _ => Err(invalid(format!(
            "The external id the reference names is carried by more than one component of \
             workspace {workspace_id}, so it addresses no one component."
        ))),
    }
}

/// One of an entity's top-level components as the component a reference
/// addressed.
fn of_component<'a>(
    entity: &'a crate::state::Entity,
    component: &'a crate::state::ComponentRecord,
) -> Addressed<'a> {
    Addressed {
        entity_id: entity.entity_id.clone(),
        component_name: component.component_name.clone(),
        composite_path: None,
        component_type_id: Some(component.component_type_id.as_str()),
        properties: &component.properties,
    }
}

/// One composite component as the component a reference addressed. It is
/// reached through the component it hangs under and the path below it, which is
/// the key [`crate::state::ComponentRecord::composite_components`] holds it
/// under.
fn of_composite<'a>(
    entity: &'a crate::state::Entity,
    component: &'a crate::state::ComponentRecord,
    composite: &'a crate::state::CompositeComponentRecord,
    composite_path: &str,
) -> Addressed<'a> {
    Addressed {
        entity_id: entity.entity_id.clone(),
        component_name: component.component_name.clone(),
        composite_path: Some(composite_path.to_string()),
        component_type_id: Some(&composite.component_type_id),
        properties: &composite.properties,
    }
}

/// The component of `entity` a `componentPath` addresses, resolved by the one
/// read-side rule every property reader shares
/// ([`crate::state::component_at_path`]).
fn at_path<'a>(
    entity: &'a crate::state::Entity,
    component_path: &str,
) -> Option<Addressed<'a>> {
    Some(match crate::state::component_at_path(entity, component_path)? {
        crate::state::ComponentAtPath::TopLevel(component) => of_component(entity, component),
        crate::state::ComponentAtPath::Composite {
            component,
            composite_path,
            composite,
        } => of_composite(entity, component, composite, composite_path),
    })
}

/// Every component of the workspace whose external-id properties carry EVERY
/// pair the reference names.
///
/// `externalIdProperty` maps a property name to the external id its value is,
/// so a component matches when each named property is one its effective
/// definition marks `isExternalId` and reads as that value — the same reading
/// of an external id `ListEntities`' `externalId` filter selects on.
///
/// BOUNDED on both sides of the scan: at most [`MAX_COMPONENTS_SCANNED`]
/// components are looked at, and the walk stops as soon as a second match
/// settles the answer — one reference addresses one component, so a further
/// match cannot change the outcome.
fn by_external_id<'a>(
    workspace: &'a crate::state::Workspace,
    external_ids: &::std::collections::HashMap<String, String>,
) -> Vec<Addressed<'a>> {
    let mut matched = Vec::new();
    let mut scanned = 0usize;
    for entity in workspace.entities.values() {
        for component in entity.components.values() {
            if matched.len() > 1 || scanned >= MAX_COMPONENTS_SCANNED {
                return matched;
            }
            scanned = scanned.saturating_add(1);
            if carries_external_ids(
                workspace,
                Some(component.component_type_id.as_str()),
                &component.properties,
                external_ids,
            ) {
                matched.push(of_component(entity, component));
            }
            for (composite_path, composite) in &component.composite_components {
                if matched.len() > 1 || scanned >= MAX_COMPONENTS_SCANNED {
                    return matched;
                }
                scanned = scanned.saturating_add(1);
                if carries_external_ids(
                    workspace,
                    Some(&composite.component_type_id),
                    &composite.properties,
                    external_ids,
                ) {
                    matched.push(of_composite(entity, component, composite, composite_path));
                }
            }
        }
    }
    matched
}

/// The most components one entry's `externalIdProperty` is resolved against.
///
/// Resolving an external id is a SCAN of the workspace's components — over
/// caller-grown state, under the store's lock — so it is capped by this
/// emulator's own ceiling rather than by how large a caller has grown the
/// workspace.
const MAX_COMPONENTS_SCANNED: usize = 10_000;

/// Whether one component's properties carry every external id pair named.
fn carries_external_ids(
    workspace: &crate::state::Workspace,
    component_type_id: Option<&str>,
    properties: &::std::collections::BTreeMap<String, crate::state::PropertyRecord>,
    external_ids: &::std::collections::HashMap<String, String>,
) -> bool {
    external_ids.iter().all(|(property_name, external_id)| {
        let Some(definition) =
            workspace.effective_property_definition(component_type_id, properties, property_name)
        else {
            return false;
        };
        if !definition.is_external_id.unwrap_or(false) {
            return false;
        }
        crate::state::latest_property_value(properties.get(property_name), Some(&definition))
            .and_then(|value| value.string_value)
            .is_some_and(|carried| carried == *external_id)
    })
}

/// Record one entry's values in the series of the property it addressed.
///
/// The property record is CREATED where the component carries none: a time
/// series property normally takes its definition from the component type the
/// component instantiates, so the component itself holds nothing for it until a
/// value is written.
fn apply(workspace: &mut crate::state::Workspace, plan: Plan) {
    let Plan {
        entity_id,
        component_name,
        composite_path,
        property_name,
        values,
    } = plan;
    let Some(entity) = workspace.entities.get_mut(&entity_id) else {
        // Unreachable: the entity was resolved under the same lock this write
        // is applied under. Logged rather than ignored so a regression that
        // breaks that is visible instead of silently dropping a write.
        ::tracing::error!(
            operation = "BatchPutPropertyValues",
            entity_id = %entity_id,
            "the entity a planned write addressed is gone"
        );
        return;
    };
    let Some(component) = entity.components.get_mut(&component_name) else {
        ::tracing::error!(
            operation = "BatchPutPropertyValues",
            entity_id = %entity_id,
            component_name = %component_name,
            "the component a planned write addressed is gone"
        );
        return;
    };
    let properties = match &composite_path {
        None => &mut component.properties,
        Some(composite_path) => match component.composite_components.get_mut(composite_path) {
            Some(composite) => &mut composite.properties,
            None => {
                ::tracing::error!(
                    operation = "BatchPutPropertyValues",
                    entity_id = %entity_id,
                    component_path = %composite_path,
                    "the composite component a planned write addressed is gone"
                );
                return;
            }
        },
    };
    let property = properties.entry(property_name).or_default();
    for (at, value) in values {
        property.record_time_series_value(at, value);
    }
}
