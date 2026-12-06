Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: neptunedata.ml-job-unknown-id-rejected-by-get-and-cancel
Issue-Shape-Id: com.amazonaws.neptunedata#AmazonNeptuneDataplane
Issue-Key: neptunedata.ml-job-unknown-id-rejected-by-get-and-cancel|run#7|AssertionError|assert (status, code) == (404, _NOT_FOUND), (
Issue-Commit: 4e6f3421a3e1298c084d59602adadff203c0a05a

# neptunedata Neptune ML job lookup/cancel answer 501 NotImplemented instead of 404 MLResourceNotFoundException for an unknown job id

> _Note: this issue was identified against the code base at commit `4e6f3421a3e1298c084d59602adadff203c0a05a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMLDataProcessingJob

## Description
Cause 1 of 1 — the Neptune ML job lookup/cancel family does not refuse a job id no job has; it answers the scaffold's HTTP 501 NotImplemented instead of the modeled 404 refusal. Failing check: neptunedata.ml-job-unknown-id-rejected-by-get-and-cancel.

AWS: Smithy model services/service-com-amazonaws-neptunedata-amazonneptunedataplane/smithy-model/com-amazonaws-neptunedata-amazonneptunedataplane.json models GetMLDataProcessingJob (GET /ml/dataprocessing/{id}), CancelMLDataProcessingJob (DELETE /ml/dataprocessing/{id}), GetMLModelTransformJob (GET /ml/modeltransform/{id}) and GetMLModelTrainingJob (GET /ml/modeltraining/{id}), each with a required `id` httpLabel and each declaring `MLResourceNotFoundException` @httpError 404 ("Raised when a specified machine-learning resource could not be found"). A Neptune cluster that holds no ML job with the supplied id therefore refuses the request with HTTP 404 and error code MLResourceNotFoundException. Recorded behavior: the message for this error class is the fixed text `Invalid ID provided. Please check whether a resource with the given ID exists.` — the whole string is fixed text; it carries no value taken from the request or from state. The refusal must not change state: a refused CancelMLDataProcessingJob must leave the id absent from ListMLDataProcessingJobs (`ids`), which already answers with an empty/valid ids list in this emulator.

Emulator: GetMLDataProcessingJob answers HTTP 501 with error code `NotImplemented` for an id no job has (assertion: "GetMLDataProcessingJob on an unknown id answered HTTP 501 'NotImplemented', expected 404 'MLResourceNotFoundException'"). The same holds for the sibling operations the check goes on to exercise — all four handlers are still scaffold stubs that return `Scaffolded::not_implemented(..)`, so no id is ever looked up and no modeled error is ever produced.

Why: a client that catches MLResourceNotFoundException to distinguish "this ML job does not exist" from a real fault never sees it. botocore surfaces the 501 as a generic/unmodeled error, so lookup-then-create and polling loops around Neptune ML jobs either abort or treat a missing job as a server outage, and a cancel of an unknown id cannot be verified as a no-op.

Fix: the four operation handlers and the ML job state they read — look the id up in the service's ML-job store and return `Err(MLResourceNotFoundException { detailed_message: "Invalid ID provided. Please check whether a resource with the given ID exists.", .. }.into())` (404) when it is absent, leaving the job list unchanged for the refused cancel. Handler files are cited under Traces.

Related but not covering this: open issue 20261204T214204Z-neptunedata-listmlmodeltrainingjobs-stub.md covers the separate ListMLModelTrainingJobs stub (the list operation), not these per-id lookups/cancel.

Traces: check neptunedata.ml-job-unknown-id-rejected-by-get-and-cancel. Handlers: services/service-com-amazonaws-neptunedata-amazonneptunedataplane/src/ops/get_ml_data_processing_job.rs (SCAFFOLDED marker line 4; `Scaffolded::not_implemented` at line 186), .../cancel_ml_data_processing_job.rs (line 4), .../get_ml_model_transform_job.rs (line 4), .../get_ml_model_training_job.rs (line 4).

## Evidence
Expected (AWS, per Smithy MLResourceNotFoundException @httpError 404): HTTP 404, Error.Code = "MLResourceNotFoundException", Error.Message = "Invalid ID provided. Please check whether a resource with the given ID exists." for GetMLDataProcessingJob, CancelMLDataProcessingJob, GetMLModelTransformJob and GetMLModelTrainingJob called with an id no job has; ListMLDataProcessingJobs still does not list that id afterwards.

Actual (emulator): HTTP 501, Error.Code = "NotImplemented". Replay assertion from the suite:
  AssertionError: GetMLDataProcessingJob on an unknown id answered HTTP 501 'NotImplemented', expected 404 'MLResourceNotFoundException'
All four handlers still carry the `//! SCAFFOLDED, NOT IMPLEMENTED:` marker and end in `Err(crate::scaffolded::Scaffolded::not_implemented("<Op>"))`, so the id is never resolved against state.

## Steps to Reproduce
1. Create a Neptune DB cluster with one db.t4g.medium writer instance in private subnets with IAM auth enabled, and wait for the instance to reach "available".
2. Build a neptunedata client against the cluster endpoint (https://<DBCluster.Endpoint>:<Port>).
3. Call ListMLDataProcessingJobs and confirm `ids` does not contain a freshly generated id (e.g. "sim2real-ml-ghost-<unique>").
4. Call GetMLDataProcessingJob(id=<that id>). Observed: HTTP 501 NotImplemented. Expected: HTTP 404 MLResourceNotFoundException with message "Invalid ID provided. Please check whether a resource with the given ID exists."
5. Repeat with CancelMLDataProcessingJob(id=<that id>), GetMLModelTransformJob(id=<that id>) and GetMLModelTrainingJob(id=<that id>) — same 501.
6. Call ListMLDataProcessingJobs again and confirm the refused cancel added no id.
