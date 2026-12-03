// SPDX-License-Identifier: CC0-1.0

//! The request shape of `StartPatientInsightsJob`, declared with the members whose
//! modelled rules its own HANDLER judges rather than the request boundary.
//!
//! WHY it is declared here instead of being taken from `src/ops/types/`. That operation is
//! served by the patient-insights RUNTIME endpoint (`hostPrefix runtime.`), which states a
//! refusal of the request itself in ITS OWN words rather than as the per-member constraint
//! clause the control plane's boundary walk renders. A member whose constraint traits the
//! walk can see is refused BEFORE any handler runs, in the framework's words — so a member
//! this endpoint words itself carries `skip_validation`, which keeps that member's own
//! constraint traits off the member schema the walk reads, and the handler judges the same
//! modelled rule itself after the endpoint's own front door has resolved the domain the
//! request addresses ([`crate::service::authorizer_refusal`]). The ORDER is the point: that
//! endpoint resolves the domain before it says anything about the request's own values.
//!
//! TWO members are declared that way, one per sentence this endpoint states:
//!
//! * the output location ([`RuntimeOutputDataConfig`]), whose `@length` / `@pattern` the
//!   handler applies itself ([`crate::state::output_location_within_shape`]) and refuses
//!   with this endpoint's ONE fixed request-validation sentence
//!   ([`crate::service::error_detail::REQUEST_VALIDATION_FAILED_MESSAGE`]);
//! * the input sources ([`RuntimeInputDataConfig`]), whose `@length` max the handler
//!   compares itself ([`crate::state::MAX_INSIGHTS_INPUT_S3_SOURCES`]) because the sentence
//!   AWS refuses an over-long list with names the KIND of job the request asked for — read
//!   off another member of the same request, which a boundary walk judging one member at a
//!   time cannot reach
//!   ([`crate::service::error_detail::insights_sources_over_limit_message`]).
//!
//! Only each member's OWN constraints are withheld. The rules of the shapes BELOW them are
//! the boundary's as before: every `S3Source$uri` of the list is still judged by that walk
//! against its `@length` and `@pattern`, because those live on that shape rather than on the
//! list member.
//!
//! The members the walk DOES judge are refused at the boundary, and the door this operation
//! is served behind words that refusal as this endpoint words it
//! ([`crate::service::authorizer_refusal::body_refusal`]), so the sentence is the same
//! wherever the rule was applied.
//!
//! Everything else about these shapes is the MODEL's, captured by the same derive the
//! generated copies use: the shape ids, the member names, the HTTP bindings and every other
//! member's constraints. Only those two members' constraints are withheld from the walk,
//! and nothing about the wire is hand-written.
//!
//! The generated copies (`src/ops/types/start_patient_insights_job_types.rs`) are rendered
//! from the model and rewritten by every model update, which takes `skip_validation` back
//! off; the operation names these explicitly, which shadows them.

use crate::ops::types::{FHIRServer, InputDataConfig, OutputDataConfig, S3Source};

smithy_macros::smithy_model!("smithy-model/com-amazonaws-connecthealth-connecthealth.json");

/// `OutputDataConfig` as the runtime endpoint reads it: the modelled shape with its one
/// member's `@length` / `@pattern` withheld from the request boundary, so the endpoint's own
/// handler is what refuses a location outside them.
///
/// The shape id is the model's, so the member travels under the model's own wire name; only
/// WHERE the rules are enforced differs.
#[smithy_macros::smithy(
    shape = "com.amazonaws.connecthealth#OutputDataConfig",
    skip_validation = ["s3OutputPath"]
)]
#[derive(Debug, Clone, Default)]
pub struct RuntimeOutputDataConfig {
    pub s3_output_path: String,
}

/// `InputDataConfig` as the runtime endpoint reads it: the modelled shape with its list
/// member's `@length` withheld from the request boundary, so the endpoint's own handler is
/// what refuses a list longer than that bound — in the words that name the kind of job it was
/// submitted for.
///
/// The shape id is the model's, so both members travel under the model's own wire names, and
/// the ELEMENTS of the list are judged by the boundary walk exactly as before; only WHERE the
/// list's own bound is enforced differs.
#[smithy_macros::smithy(
    shape = "com.amazonaws.connecthealth#InputDataConfig",
    skip_validation = ["s3Sources"]
)]
#[derive(Debug, Clone, Default)]
pub struct RuntimeInputDataConfig {
    pub fhir_server: Option<FHIRServer>,
    pub s3_sources: Option<Vec<S3Source>>,
}

impl RuntimeInputDataConfig {
    /// How many input sources this request carried — the count the bound is compared
    /// against, and the count the refusal names. An absent list carries none.
    pub fn source_count(&self) -> usize {
        self.s3_sources.as_ref().map_or(0, Vec::len)
    }

    /// This configuration as the modelled shape the job RECORD holds and every reader of a
    /// job projects — the one place the two spellings of one shape meet.
    pub fn as_modelled(&self) -> InputDataConfig {
        InputDataConfig {
            fhir_server: self.fhir_server.clone(),
            s3_sources: self.s3_sources.clone(),
        }
    }
}

impl RuntimeOutputDataConfig {
    /// This configuration as the modelled shape the job RECORD holds and every reader of a
    /// job projects — the one place the two spellings of one shape meet.
    pub fn as_modelled(&self) -> OutputDataConfig {
        OutputDataConfig {
            s3_output_path: self.s3_output_path.clone(),
        }
    }
}

/// `StartPatientInsightsJobRequest`, with the input sources declared as
/// [`RuntimeInputDataConfig`] and the output location as [`RuntimeOutputDataConfig`].
#[smithy_macros::smithy(shape = "com.amazonaws.connecthealth#StartPatientInsightsJobRequest")]
#[derive(Debug, Clone, Default)]
pub struct StartPatientInsightsJobInput {
    pub domain_id: String,
    pub patient_context: crate::ops::types::PatientInsightsPatientContext,
    pub insights_context: crate::ops::types::InsightsContext,
    pub encounter_context: crate::ops::types::PatientInsightsEncounterContext,
    pub user_context: crate::ops::types::UserContext,
    pub input_data_config: RuntimeInputDataConfig,
    pub output_data_config: RuntimeOutputDataConfig,
    pub client_token: Option<String>,
}
