// SPDX-License-Identifier: CC0-1.0

//! How a JOB identifier that names no job of this account is refused, driven end to end
//! over HTTP through the same `MultiServiceRouter` the emulator boots (`crate::support`).
//!
//! # The rule
//!
//! Every job identifier member of this service admits TWO spellings of one job — the job's
//! ARN, and the bare id or name the same `@pattern` carries beside it
//! (`smithy_query(query="operation",operation="StopModelInvocationJob,GetModelCustomizationJob,StopAdvancedPromptOptimizationJob")`)
//! — and the two are not refused alike when neither names a stored job:
//!
//! * an ARN of the Region the request addresses names a resource directly, so one that
//!   resolves to nothing is a resource that is not there: 404 `ResourceNotFoundException`;
//! * a bare id or name has to be RESOLVED to an ARN first, against the account and Region
//!   the request addresses, and WHICH answer one that resolves to none draws is recorded
//!   per family ([`Family::unresolvable_bare_answer`]): the members documented as carrying
//!   the job's ARN report an identifier this service could not use (400
//!   `ValidationException`, [`ARN_INVALID`] / [`JOB_IDENTIFIER_INVALID`]), while the member
//!   documenting the bare ID as a way to address the job reports the job as missing (404);
//! * an ARN whose Region field is not the one the request addresses names no job this
//!   endpoint serves at all, so it is refused as an invalid ARN (400 `ValidationException`)
//!   before any lookup, rather than resolved and reported missing.
//!
//! Every sentence is recorded behaviour (`simparity-wire-aws-v1`). For the resource types
//! this service reads an ARN of ahead of every handler
//! (`state::SELF_VALIDATED_RESOURCE_TYPES`, driven by `arn_inputs.rs`) the cross-Region
//! refusal is worded as that catalog's own sentence
//! ([`ARN_INVALID_FOR_SERVICE_REGION`]) — which is why the rows below carry the sentence
//! per family rather than one for all of them.
//!
//! # What the table below generalises over
//!
//! One row per independent input along the axes the rule spans: the job FAMILY whose
//! identifier it is (three, each with its own ARN form and its own sentence), the OPERATION
//! reaching it (the read and the stop of each family — a GET and a POST with a sub-resource
//! segment), the FORM of the identifier (a bare id of the length the ARN's own id segment
//! carries, a bare name, a well-formed ARN nothing minted, an ARN of another Region, and
//! the ARN of a job that exists in another Region), and whether a job of that family exists
//! at all. The positive controls assert the other half of the rule: a bare spelling that
//! DOES resolve still addresses its job, so nothing here refuses a usable identifier.

use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_bedrock_amazonbedrockcontrolplaneservice as bedrock;

use bedrock::ops::types::{OutputDataConfig, TrainingDataConfig, ValidationDataConfig};
use bedrock::state::ModelCustomizationJobRecord;

use crate::support::{emulator, label, Emulator, Reply, ACCOUNT, REGION};

/// Another Region, for the rows whose identifier names one the request does not address.
const ELSEWHERE: &str = "eu-central-1";

/// What this service answers for an identifier member documented as the job's ARN that it
/// cannot read as one. Written out here rather than read off the crate, so the recorded
/// sentence is pinned by this suite independently of the constant that produces it.
const ARN_INVALID: &str = "The provided ARN is invalid.";

/// What this service answers for a `ModelCustomizationJobIdentifier` — documented as an
/// identifier rather than as an ARN — that is no job ARN and resolves to no job.
const JOB_IDENTIFIER_INVALID: &str = "The provided job identifier is invalid.";

/// What this service answers for an ARN of one of the resource types it reads ahead of
/// every handler when that ARN names another Region (`arn_inputs.rs`).
const ARN_INVALID_FOR_SERVICE_REGION: &str = "The provided ARN is invalid for the service region";

/// The job families this suite drives, each by the two operations its identifier reaches.
#[derive(Clone, Copy, Debug)]
enum Family {
    /// `Get`/`StopModelInvocationJob`, `jobIdentifier` a `ModelInvocationJobIdentifier`.
    BatchInference,
    /// `Get`/`StopModelCustomizationJob`, `jobIdentifier` a
    /// `ModelCustomizationJobIdentifier`.
    Customization,
    /// `Get`/`StopAdvancedPromptOptimizationJob`, `jobIdentifier` an
    /// `AdvancedPromptOptimizationJobIdentifier`.
    PromptOptimization,
}

impl Family {
    /// The path a read of this family's job is bound to, as the model binds it.
    fn read_path(self, identifier: &str) -> String {
        match self {
            Self::BatchInference => format!("/model-invocation-job/{}", label(identifier)),
            Self::Customization => format!("/model-customization-jobs/{}", label(identifier)),
            Self::PromptOptimization => {
                format!("/advanced-prompt-optimization-jobs/{}", label(identifier))
            }
        }
    }

    /// The path a stop of this family's job is bound to.
    fn stop_path(self, identifier: &str) -> String {
        format!("{}/stop", self.read_path(identifier))
    }

    /// The sentence a value this family's identifier cannot be read as its job's ARN is
    /// refused with.
    fn identifier_sentence(self) -> &'static str {
        match self {
            Self::BatchInference | Self::PromptOptimization => ARN_INVALID,
            Self::Customization => JOB_IDENTIFIER_INVALID,
        }
    }

    /// What a BARE spelling that resolves to no job of the addressed account and Region is
    /// answered with. A CATALOG, read off `simparity-wire-aws-v1` rather than one rule over
    /// every job, because the corpus records the two answers for the two kinds of member:
    ///
    /// * the batch inference and customization job members are documented as carrying the
    ///   job's ARN ("The Amazon Resource Name (ARN) of the batch inference job to stop",
    ///   "Identifier for the customization job"), and a bare value that resolves to nothing
    ///   leaves this service no ARN to report missing, so it reports an identifier it could
    ///   not use — 400 `ValidationException` in that member's own sentence;
    /// * the advanced prompt optimization job member documents the bare ID as a way to
    ///   address the job ("The ARN or ID of the advanced prompt optimization job to stop"),
    ///   so an id that resolves to nothing is the job being missing — 404
    ///   `ResourceNotFoundException` in this service's wording for that family.
    fn unresolvable_bare_answer(self, identifier: &str) -> Expect {
        match self {
            Self::BatchInference | Self::Customization => Expect {
                status: 400,
                code: "ValidationException",
                message: self.identifier_sentence().to_string(),
            },
            Self::PromptOptimization => Expect {
                status: 404,
                code: "ResourceNotFoundException",
                message: format!("Cannot find advanced prompt optimization job {identifier}."),
            },
        }
    }

    /// The sentence an ARN of this family naming another Region is refused with: the
    /// catalog's own for the families this service reads ahead of the handlers, and the
    /// family's identifier sentence for the one it does not.
    fn foreign_region_sentence(self) -> &'static str {
        match self {
            Self::BatchInference | Self::Customization => ARN_INVALID_FOR_SERVICE_REGION,
            Self::PromptOptimization => ARN_INVALID,
        }
    }

    /// The BARE spellings of this family's identifier that resolve to no job: the forms the
    /// member's own `@pattern` admits beside the ARN, so each one reaches the handler rather
    /// than the modelled constraint ahead of it. The two job families whose pattern spells
    /// the bare alternative as `[a-z0-9]{12}` can only carry an id of exactly that length;
    /// the customization job's spells a NAME
    /// (`^(arn:…)|([a-zA-Z0-9](-*[a-zA-Z0-9\+\-\.])*)$`), so its rows span a name's own
    /// forms.
    fn bare_forms(self) -> Vec<(&'static str, &'static str)> {
        match self {
            Self::BatchInference | Self::PromptOptimization => vec![
                ("a bare 12-character id nothing minted", "aaaaaaaaaaaa"),
                ("a bare 12-character id of digits", "012345678901"),
            ],
            Self::Customization => vec![
                ("a bare name no job carries", "no-such-job"),
                ("a bare one-character name", "z"),
                ("a bare name carrying the forms its pattern admits", "Job.1-x"),
            ],
        }
    }

    /// An ARN of this family's form in `region`, naming `id`.
    fn arn(self, region: &str, id: &str) -> String {
        match self {
            Self::BatchInference => {
                format!("arn:aws:bedrock:{region}:{ACCOUNT}:model-invocation-job/{id}")
            }
            // `ModelCustomizationJobArn` carries the base model between the resource type
            // and the job's own id.
            Self::Customization => format!(
                "arn:aws:bedrock:{region}:{ACCOUNT}:model-customization-job/{}/{id}",
                customization_base_model()
            ),
            Self::PromptOptimization => format!(
                "arn:aws:bedrock:{region}:{ACCOUNT}:advanced-prompt-optimization-job/{id}"
            ),
        }
    }
}

/// The base model segment a `model-customization-job` ARN carries: a model the published
/// catalog serves, so the ARN is one the member's own `@pattern` admits.
fn customization_base_model() -> &'static str {
    bedrock::state::FOUNDATION_MODELS
        .iter()
        .find(|model| {
            model
                .customizations_supported
                .contains(&bedrock::state::CUSTOMIZATION_TYPE_FINE_TUNING)
        })
        .map(|model| model.model_id)
        .expect("the published catalog must carry a fine-tuning base model")
}

/// What one identifier must be answered with: the status, the wire error code and the exact
/// `$.message` — empty when the row pins the status and the code only, because the wording
/// of that answer is another suite's rule.
#[derive(Debug)]
struct Expect {
    status: u16,
    code: &'static str,
    message: String,
}

/// One row: a family, an identifier no job of the addressed Region answers to, and the
/// answer the rule demands.
struct Case {
    case: String,
    family: Family,
    identifier: String,
    expect: Expect,
}

/// Every identifier this suite refuses, one row per form the rule distinguishes.
fn cases(stored_prompt_optimization_arn: &str) -> Vec<Case> {
    let mut cases = Vec::new();
    for family in [
        Family::BatchInference,
        Family::Customization,
        Family::PromptOptimization,
    ] {
        // A BARE spelling that resolves to no job. WHICH answer that draws is recorded per
        // family ([`Family::unresolvable_bare_answer`]): the two families whose member
        // documents the job's ARN report an identifier they could not use, while the one
        // whose member documents the bare ID as a way to address the job reports the job as
        // missing.
        for (form, identifier) in family.bare_forms() {
            cases.push(Case {
                case: format!("{family:?}: {form}"),
                family,
                identifier: identifier.to_string(),
                expect: family.unresolvable_bare_answer(identifier),
            });
        }

        // A well-formed ARN of this Region that nothing minted: a resource that is not
        // there.
        cases.push(Case {
            case: format!("{family:?}: a well-formed ARN nothing minted"),
            family,
            identifier: family.arn(REGION, "bbbbbbbbbbbb"),
            expect: Expect {
                status: 404,
                code: "ResourceNotFoundException",
                message: String::new(),
            },
        });

        // An ARN naming ANOTHER Region: no job this endpoint serves, refused before the
        // lookup.
        cases.push(Case {
            case: format!("{family:?}: an ARN naming another Region"),
            family,
            identifier: family.arn(ELSEWHERE, "cccccccccccc"),
            expect: Expect {
                status: 400,
                code: "ValidationException",
                message: family.foreign_region_sentence().to_string(),
            },
        });
    }

    // The ARN of a job that EXISTS, in another Region: refused for its Region like any
    // other, so "the job is somewhere" is not what decides the answer.
    cases.push(Case {
        case: "PromptOptimization: the ARN of a job of another Region".to_string(),
        family: Family::PromptOptimization,
        identifier: stored_prompt_optimization_arn.to_string(),
        expect: Expect {
            status: 400,
            code: "ValidationException",
            message: Family::PromptOptimization
                .foreign_region_sentence()
                .to_string(),
        },
    });
    cases
}

/// The `$.message` of an error envelope, or the empty string when it carries none.
fn message(reply: &Reply) -> String {
    reply
        .body
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Create an advanced prompt optimization job in `region` and hand back its `jobArn`.
async fn given_prompt_optimization_job(emu: &Emulator, region: &str, name: &str) -> String {
    let created = emu
        .call_in_region(
            region,
            "POST",
            "/advanced-prompt-optimization-jobs",
            Some(json!({
                "jobName": name,
                "inputConfig": { "s3Uri": "s3://prompt-optimization-input/templates.jsonl" },
                "outputConfig": { "s3Uri": "s3://prompt-optimization-output/results/" },
                "modelConfigurations": [{ "modelId": "anthropic.claude-v2" }],
            })),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "setup: the create in {region} must answer 200, got {} {:?}",
        created.status, created.body
    );
    created.text("jobArn")
}

/// Submit a batch inference job in the suite's Region and hand back its `jobArn`.
async fn given_batch_inference_job(emu: &Emulator, name: &str) -> String {
    let model_id = bedrock::state::FOUNDATION_MODELS
        .first()
        .map(|model| model.model_id)
        .expect("the published catalog must carry a model");
    let created = emu
        .call(
            "POST",
            "/model-invocation-job",
            Some(json!({
                "jobName": name,
                "roleArn": "arn:aws:iam::000000000000:role/bedrock-batch-inference",
                "modelId": model_id,
                "inputDataConfig": {
                    "s3InputDataConfig": { "s3Uri": "s3://batch-inference-in/prompts.jsonl" }
                },
                "outputDataConfig": {
                    "s3OutputDataConfig": { "s3Uri": "s3://batch-inference-out/" }
                },
            })),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "setup: the batch inference create must answer 200, got {} {:?}",
        created.status, created.body
    );
    created.text("jobArn")
}

/// Store the job an admitted `CreateModelCustomizationJob` would have written in the suite's
/// Region, through the state helpers the create itself uses, and hand back its ARN and its
/// name.
fn given_customization_job(emu: &Emulator, name: &str) -> (String, String) {
    let state = bedrock::state::service_state(&*emu.engine)
        .expect("the shared engine carries this service's store");
    let base_model = customization_base_model();
    let now = SystemTime::now();
    let mut store = state.lock();
    let job_id = store.mint_model_customization_job_id(now);
    let model_id = store.mint_custom_model_id(now);
    let arn = bedrock::state::model_customization_job_arn(REGION, base_model, &job_id);
    let record = ModelCustomizationJobRecord {
        arn: arn.clone(),
        name: name.to_string(),
        region: REGION.to_string(),
        client_request_token: None,
        role_arn: "arn:aws:iam::000000000000:role/bedrock-customization".to_string(),
        output_model_name: "CustomizedModel".to_string(),
        output_model_arn: bedrock::state::custom_model_arn(REGION, base_model, &model_id),
        base_model_arn: bedrock::state::foundation_model_arn(REGION, base_model),
        customization_type: bedrock::state::CUSTOMIZATION_TYPE_FINE_TUNING,
        output_model_kms_key_arn: None,
        hyper_parameters: None,
        training_data_config: TrainingDataConfig {
            s3_uri: Some("s3://customization-data/train.jsonl".to_string()),
            invocation_logs_config: None,
        },
        validation_data_config: ValidationDataConfig::default(),
        output_data_config: OutputDataConfig {
            s3_uri: "s3://customization-output/".to_string(),
        },
        vpc_config: None,
        customization_config: None,
        job_tags: Vec::new(),
        custom_model_tags: Vec::new(),
        status: bedrock::state::MODEL_CUSTOMIZATION_JOB_STATUS_IN_PROGRESS,
        completed_due_at: Some(now + bedrock::state::MODEL_CUSTOMIZATION_JOB_COMPLETE_AFTER),
        stopped_due_at: None,
        created_at: now,
        last_modified_at: now,
        ended_at: None,
    };
    store
        .model_customization_job_names
        .insert((REGION.to_string(), name.to_string()), arn.clone());
    store.model_customization_jobs.insert(arn.clone(), record);
    (arn, name.to_string())
}

/// RULE: an identifier no job of the addressed account and Region answers to is refused as
/// the spelling it is — the ARN of a job nothing minted as a missing resource, a bare value
/// that resolves to nothing in the answer the corpus records for its family, and an ARN
/// naming another Region as an ARN this endpoint cannot read — on the read and on the stop
/// alike.
#[tokio::test]
async fn an_identifier_naming_no_job_is_refused_as_the_spelling_it_is() {
    let emu = emulator();
    // One job of ANOTHER Region, so a row can carry the ARN of a job that exists.
    let elsewhere_arn =
        given_prompt_optimization_job(&emu, ELSEWHERE, "optimization-elsewhere").await;

    for case in cases(&elsewhere_arn) {
        for (operation, path) in [
            ("read", case.family.read_path(&case.identifier)),
            ("stop", case.family.stop_path(&case.identifier)),
        ] {
            let method = if operation == "read" { "GET" } else { "POST" };
            let reply = emu.call(method, &path, None).await;
            assert_eq!(
                (reply.status, reply.error.as_deref()),
                (case.expect.status, Some(case.expect.code)),
                "case {:?} ({operation}): expected {} {}, got {} {:?}",
                case.case,
                case.expect.status,
                case.expect.code,
                reply.status,
                reply.body
            );
            if !case.expect.message.is_empty() {
                assert_eq!(
                    message(&reply),
                    case.expect.message,
                    "case {:?} ({operation}): expected the fixed sentence {:?}, got {:?}",
                    case.case,
                    case.expect.message,
                    message(&reply)
                );
            }
        }
    }
}

/// RULE, the disclosure half: a refusal of an identifier this service cannot read carries
/// the sentence and NOTHING of the request — not the value submitted, not the member that
/// carried it, not the Region looked in — so the message cannot be used to probe the store.
#[tokio::test]
async fn an_unreadable_identifier_refusal_discloses_nothing_of_the_request() {
    let emu = emulator();
    let elsewhere_arn =
        given_prompt_optimization_job(&emu, ELSEWHERE, "optimization-elsewhere").await;

    for case in cases(&elsewhere_arn) {
        if case.expect.status != 400 {
            continue;
        }
        let reply = emu
            .call("GET", &case.family.read_path(&case.identifier), None)
            .await;
        let answered = message(&reply);
        for forbidden in [case.identifier.as_str(), REGION, "jobIdentifier"] {
            assert!(
                !answered.contains(forbidden),
                "case {:?}: the refusal must not carry {forbidden:?}, got {answered:?}",
                case.case
            );
        }
    }
}

/// RULE, the other half: a bare spelling that DOES resolve still addresses its job, so the
/// refusals above are about identifiers that resolve to nothing and not about the bare form.
#[tokio::test]
async fn a_bare_spelling_that_resolves_still_addresses_its_job() {
    let emu = emulator();

    // Batch inference: the minted id inside the job's own ARN.
    let batch_arn = given_batch_inference_job(&emu, "batch-resolvable").await;
    let batch_id = batch_arn
        .rsplit_once('/')
        .map(|(_, id)| id.to_string())
        .unwrap_or_else(|| panic!("{batch_arn} must carry a model-invocation-job/<id> tail"));
    // Advanced prompt optimization: the same, in the Region the request addresses.
    let optimization_arn =
        given_prompt_optimization_job(&emu, REGION, "optimization-resolvable").await;
    let optimization_id = optimization_arn
        .rsplit_once('/')
        .map(|(_, id)| id.to_string())
        .unwrap_or_else(|| panic!("{optimization_arn} must carry a job id tail"));
    // Customization: the bare `jobName`.
    let (customization_arn, customization_name) =
        given_customization_job(&emu, "customization-resolvable");

    for (case, family, bare, arn) in [
        (
            "the batch inference job's minted id",
            Family::BatchInference,
            batch_id,
            batch_arn,
        ),
        (
            "the optimization job's minted id",
            Family::PromptOptimization,
            optimization_id,
            optimization_arn,
        ),
        (
            "the customization job's name",
            Family::Customization,
            customization_name,
            customization_arn,
        ),
    ] {
        let by_bare = emu.call("GET", &family.read_path(&bare), None).await;
        assert_eq!(
            by_bare.status, 200,
            "case {case:?}: a bare spelling that resolves must address its job, got {} {:?}",
            by_bare.status, by_bare.body
        );
        assert_eq!(
            by_bare.text("jobArn"),
            arn,
            "case {case:?}: the bare spelling must address the job the ARN names, got {:?}",
            by_bare.body
        );
        let by_arn = emu.call("GET", &family.read_path(&arn), None).await;
        assert_eq!(
            by_arn.text("jobArn"),
            by_bare.text("jobArn"),
            "case {case:?}: both spellings must report one job, got {:?} and {:?}",
            by_arn.body,
            by_bare.body
        );
    }
}
