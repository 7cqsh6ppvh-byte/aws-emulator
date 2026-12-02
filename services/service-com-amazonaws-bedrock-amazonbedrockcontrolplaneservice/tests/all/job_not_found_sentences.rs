// SPDX-License-Identifier: CC0-1.0

//! The SENTENCE a job ARN that names no job is reported missing with, driven end to end over
//! HTTP through the same `MultiServiceRouter` the emulator boots (`crate::support`).
//!
//! # The rule
//!
//! A `jobIdentifier` spelled as the job's own ARN addresses a job directly, so one that
//! names no job of this account in the Region the request addresses is reported with the
//! modelled `ResourceNotFoundException` (404) in the FIXED sentence Amazon Bedrock words
//! that error class with for the operation that was called — fixed text carrying no part of
//! the request: not the identifier submitted, not the account, not the Region looked in.
//! Which sentence that is, is recorded per operation rather than per resource: the read and
//! the stop of a model customization job answer ONE sentence, while the read and the stop of
//! a batch inference job answer two DIFFERENT ones, so a client can tell the two refusals
//! apart ([`Surface::not_found_sentence`]).
//!
//! `job_identifier_refusals.rs` drives WHICH answer each spelling of an identifier draws
//! (404 against the 400 a bare value that resolves to nothing draws); this suite is about
//! the wording of the 404, and the one 400 sentence a bare customization job name draws,
//! which is fixed text for the same reason.
//!
//! # What the table below generalises over
//!
//! One row per independent input along the axes the rule spans: the OPERATION reaching the
//! identifier (four, two per family — a GET and a POST with a `/stop` segment), and the ARN
//! the request carries, which differs along every variable part an ARN of that family has
//! (the job id, and for a customization job the base model segment its ARN carries as well),
//! including ids and base models no recording cited. The positive control asserts the other
//! half: a job that IS stored is still addressed by its ARN, so these rows are refused for
//! naming no job rather than because the surface refuses everything.

use serde_json::{json, Value};
use service_com_amazonaws_bedrock_amazonbedrockcontrolplaneservice as bedrock;

use crate::support::{emulator, label, Emulator, Reply, ACCOUNT, REGION};

/// What a read of a MODEL CUSTOMIZATION job ARN that names no job answers, and what its stop
/// answers too. Written out here rather than read off the crate, so the recorded sentence is
/// pinned by this suite independently of the constant that produces it.
const CUSTOMIZATION_JOB_NOT_FOUND: &str = "Model-Customization job not found.";

/// What a READ of a batch inference job ARN that names no job answers.
const INVOCATION_JOB_NOT_FOUND_ON_READ: &str = "InvokeModel-Job not found.";

/// What a STOP of a batch inference job ARN that names no job answers — deliberately NOT the
/// sentence the read answers.
const INVOCATION_JOB_NOT_FOUND_ON_STOP: &str = "The provided batch inference job was not found.";

/// What a bare `ModelCustomizationJobIdentifier` that is no job ARN and resolves to no job
/// answers: the fixed `ValidationException` sentence of that member.
const JOB_IDENTIFIER_INVALID: &str = "The provided job identifier is invalid.";

/// The four operations this suite drives, one per `(family, operation)` pair the rule
/// distinguishes.
#[derive(Clone, Copy, Debug)]
enum Surface {
    /// `GetModelCustomizationJob`, `GET /model-customization-jobs/{jobIdentifier}`.
    ReadCustomization,
    /// `StopModelCustomizationJob`, `POST /model-customization-jobs/{jobIdentifier}/stop`.
    StopCustomization,
    /// `GetModelInvocationJob`, `GET /model-invocation-job/{jobIdentifier}`.
    ReadInvocation,
    /// `StopModelInvocationJob`, `POST /model-invocation-job/{jobIdentifier}/stop`.
    StopInvocation,
}

impl Surface {
    /// Every surface the rule spans.
    const ALL: &'static [Self] = &[
        Self::ReadCustomization,
        Self::StopCustomization,
        Self::ReadInvocation,
        Self::StopInvocation,
    ];

    /// The HTTP method and path this operation is bound to, as the model binds them.
    fn request(self, identifier: &str) -> (&'static str, String) {
        let identifier = label(identifier);
        match self {
            Self::ReadCustomization => {
                ("GET", format!("/model-customization-jobs/{identifier}"))
            }
            Self::StopCustomization => (
                "POST",
                format!("/model-customization-jobs/{identifier}/stop"),
            ),
            Self::ReadInvocation => ("GET", format!("/model-invocation-job/{identifier}")),
            Self::StopInvocation => {
                ("POST", format!("/model-invocation-job/{identifier}/stop"))
            }
        }
    }

    /// The sentence a job ARN this operation can read, naming no stored job, is refused with.
    ///
    /// A CATALOG rather than one sentence over every job: the corpus records the two
    /// customization operations answering alike and the two batch inference operations
    /// answering their own way, so each is a row here.
    fn not_found_sentence(self) -> &'static str {
        match self {
            Self::ReadCustomization | Self::StopCustomization => CUSTOMIZATION_JOB_NOT_FOUND,
            Self::ReadInvocation => INVOCATION_JOB_NOT_FOUND_ON_READ,
            Self::StopInvocation => INVOCATION_JOB_NOT_FOUND_ON_STOP,
        }
    }

    /// The ARNs of this operation's family that name no job, each differing from the others
    /// in a variable part of that family's ARN form.
    fn missing_job_arns(self) -> Vec<(String, String)> {
        match self {
            Self::ReadCustomization | Self::StopCustomization => {
                // `ModelCustomizationJobArn` carries the base model between the resource type
                // and the job's own id, so the rows differ in BOTH: two base models the
                // published catalog offers for fine tuning, and ids of the forms the member's
                // own pattern admits.
                customization_base_models()
                    .into_iter()
                    .zip(["30839b8b5909", "aaaaaaaaaaaa", "0123456789ab"])
                    .map(|(base_model, job_id)| {
                        (
                            format!("the base model {base_model} and the id {job_id}"),
                            format!(
                                "arn:aws:bedrock:{REGION}:{ACCOUNT}:model-customization-job/\
                                 {base_model}/{job_id}"
                            ),
                        )
                    })
                    .collect()
            }
            // `ModelInvocationJobArn` carries a bare `[a-z0-9]{12}` id, so the rows span the
            // forms that alphabet takes.
            Self::ReadInvocation | Self::StopInvocation => {
                ["82c457db1a5e", "aaaaaaaaaaaa", "012345678901"]
                    .into_iter()
                    .map(|job_id| {
                        (
                            format!("the id {job_id}"),
                            format!(
                                "arn:aws:bedrock:{REGION}:{ACCOUNT}:model-invocation-job/{job_id}"
                            ),
                        )
                    })
                    .collect()
            }
        }
    }
}

/// Base model segments a `model-customization-job` ARN may carry: models the PUBLISHED
/// catalog offers fine tuning for, so each ARN is one the member's own `@pattern` admits.
fn customization_base_models() -> Vec<&'static str> {
    let models: Vec<&'static str> = bedrock::state::FOUNDATION_MODELS
        .iter()
        .filter(|model| {
            model
                .customizations_supported
                .contains(&bedrock::state::CUSTOMIZATION_TYPE_FINE_TUNING)
        })
        .map(|model| model.model_id)
        .take(3)
        .collect();
    assert!(
        models.len() >= 2,
        "case setup: the published catalog must offer fine tuning for at least two models, \
         got {models:?}"
    );
    models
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

/// Submit a batch inference job in the suite's Region and hand back its `jobArn`, so the
/// positive control addresses a job that really is stored.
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
        "case setup: the batch inference create must answer 200, got {} {:?}",
        created.status, created.body
    );
    created.text("jobArn")
}

/// RULE: a job ARN naming no job of this account and Region is reported missing with the
/// FIXED sentence the called operation words that error class with, over every variable part
/// such an ARN has.
#[tokio::test]
async fn a_job_arn_that_names_no_job_is_reported_in_one_fixed_sentence() {
    let emu = emulator();

    for surface in Surface::ALL {
        let expected = surface.not_found_sentence();
        for (form, identifier) in surface.missing_job_arns() {
            let case = format!("{surface:?}: {form}");
            let (method, path) = surface.request(&identifier);
            let reply = emu.call(method, &path, None).await;
            assert_eq!(
                (reply.status, reply.error.as_deref()),
                (404, Some("ResourceNotFoundException")),
                "case {case:?}: an ARN naming no job is a missing resource (404 \
                 ResourceNotFoundException), got {} {:?}",
                reply.status,
                reply.body
            );
            let answered = message(&reply);
            assert_eq!(
                answered, expected,
                "case {case:?}: expected the fixed sentence {expected:?}, got {answered:?}"
            );
        }
    }
}

/// RULE, the disclosure half: the sentence carries NO part of the request — not the
/// identifier, not the account, not the Region — so one ARN's refusal is the same text as
/// another's and the message cannot be used to probe the store.
#[tokio::test]
async fn the_missing_job_sentence_carries_no_part_of_the_request() {
    let emu = emulator();

    for surface in Surface::ALL {
        let mut answered_sentences = Vec::new();
        for (form, identifier) in surface.missing_job_arns() {
            let case = format!("{surface:?}: {form}");
            let (method, path) = surface.request(&identifier);
            let answered = message(&emu.call(method, &path, None).await);
            for forbidden in [identifier.as_str(), ACCOUNT, REGION] {
                assert!(
                    !answered.contains(forbidden),
                    "case {case:?}: the sentence must not carry {forbidden:?}, got {answered:?}"
                );
            }
            answered_sentences.push((case, answered));
        }
        let (first_case, first) = answered_sentences
            .first()
            .expect("every surface carries at least one row")
            .clone();
        for (case, answered) in &answered_sentences {
            assert_eq!(
                answered, &first,
                "case {case:?}: every ARN of one operation draws ONE sentence, got {answered:?} \
                 where {first_case:?} got {first:?}"
            );
        }
    }
}

/// The sentence one surface answers for the first ARN of its family that names no job.
async fn missing_job_sentence(emu: &Emulator, surface: Surface) -> String {
    let (form, identifier) = surface
        .missing_job_arns()
        .into_iter()
        .next()
        .expect("every surface carries at least one row");
    let (method, path) = surface.request(&identifier);
    let reply = emu.call(method, &path, None).await;
    assert_eq!(
        reply.status, 404,
        "case {surface:?} ({form}): expected 404, got {} {:?}",
        reply.status, reply.body
    );
    message(&reply)
}

/// RULE, the per-OPERATION half: the stop and the read of the batch inference job answer
/// DIFFERENT sentences, while the stop and the read of the customization job answer one — so
/// the catalog above is read per operation rather than per resource family.
#[tokio::test]
async fn the_sentences_are_worded_per_operation() {
    let emu = emulator();

    let read_customization = missing_job_sentence(&emu, Surface::ReadCustomization).await;
    let stop_customization = missing_job_sentence(&emu, Surface::StopCustomization).await;
    let read_invocation = missing_job_sentence(&emu, Surface::ReadInvocation).await;
    let stop_invocation = missing_job_sentence(&emu, Surface::StopInvocation).await;

    assert_eq!(
        read_customization, stop_customization,
        "case the customization job: the read and the stop answer ONE sentence, got {:?} and \
         {:?}",
        read_customization, stop_customization
    );
    assert_ne!(
        read_invocation, stop_invocation,
        "case the batch inference job: the read and the stop answer DIFFERENT sentences, both \
         answered {read_invocation:?}"
    );
    assert_ne!(
        read_invocation, read_customization,
        "case across families: the two reads answer their own sentences, both answered \
         {read_invocation:?}"
    );
}

/// RULE, the other half of the identifier split for a customization job: a bare NAME that
/// resolves to no job is unusable input rather than a missing resource, in that member's own
/// fixed sentence — the leg of this surface that is a `ValidationException`.
#[tokio::test]
async fn a_bare_customization_job_name_that_resolves_to_nothing_is_unusable_input() {
    let emu = emulator();

    // Names the member's `@pattern` admits beside an ARN
    // (`^…|([a-zA-Z0-9](-*[a-zA-Z0-9\+\-\.])*)$`), none of them a job of this account.
    for name in ["no-such-job", "z", "Job.1-x"] {
        for surface in [Surface::ReadCustomization, Surface::StopCustomization] {
            let case = format!("{surface:?}: the bare name {name:?}");
            let (method, path) = surface.request(name);
            let reply = emu.call(method, &path, None).await;
            assert_eq!(
                (reply.status, reply.error.as_deref()),
                (400, Some("ValidationException")),
                "case {case:?}: a bare name resolving to no job is unusable input (400 \
                 ValidationException), got {} {:?}",
                reply.status,
                reply.body
            );
            let answered = message(&reply);
            assert_eq!(
                answered, JOB_IDENTIFIER_INVALID,
                "case {case:?}: expected the fixed sentence {JOB_IDENTIFIER_INVALID:?}, got \
                 {answered:?}"
            );
        }
    }
}

/// RULE, the positive control: a job that IS stored is still addressed by its own ARN on both
/// of its operations, so the rows above are refused for naming no job.
#[tokio::test]
async fn a_stored_job_is_still_addressed_by_its_arn() {
    let emu = emulator();
    let job_arn = given_batch_inference_job(&emu, "batch-stored").await;

    let (method, path) = Surface::ReadInvocation.request(&job_arn);
    let read = emu.call(method, &path, None).await;
    assert_eq!(
        read.status, 200,
        "case the stored job: its own ARN must still read it back, got {} {:?}",
        read.status, read.body
    );
    assert_eq!(
        read.text("jobArn"),
        job_arn,
        "case the stored job: the read must report the job the ARN names, got {:?}",
        read.body
    );

    let (method, path) = Surface::StopInvocation.request(&job_arn);
    let stopped = emu.call(method, &path, None).await;
    assert_eq!(
        stopped.status, 200,
        "case the stored job: its own ARN must still stop it, got {} {:?}",
        stopped.status, stopped.body
    );
}
