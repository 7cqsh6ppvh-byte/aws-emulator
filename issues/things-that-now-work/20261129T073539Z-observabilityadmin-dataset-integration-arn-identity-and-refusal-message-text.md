Issue-Source: trace-sweep-divergence
Issue-Trace: observabilityadmin-dataset-integration-lifecycle
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: observabilityadmin-dataset-integration-lifecycle
Issue-Shape-Id: com.amazonaws.observabilityadmin#ObservabilityAdmin
Issue-Key: observabilityadmin|GetDatasetIntegration|2xx->4xx|$.Arn
Issue-Key: observabilityadmin|GetDatasetIntegration|2xx->4xx|$.CreatedAt
Issue-Key: observabilityadmin|GetDatasetIntegration|2xx->4xx|$.RoleArn
Issue-Key: observabilityadmin|GetDatasetIntegration|2xx->4xx|$.UpdatedAt
Issue-Key: observabilityadmin|GetDatasetIntegration|2xx->4xx|status
Issue-Key: observabilityadmin|CreateDatasetIntegration|2xx->2xx|$.Arn
Issue-Key: observabilityadmin|ListDatasetIntegrations|2xx->2xx|$.DatasetIntegrationSummaries[*]
Issue-Key: observabilityadmin|GetDatasetIntegration|4xx->4xx|$.Message
Issue-Key: observabilityadmin|CreateDatasetIntegration|4xx->4xx|$.Message
Issue-Commit: 31cc403884d562231f7617afd77513f189a63ec8

# Dataset integration ARN identity and refusal message text diverge from AWS

> _Note: this issue was identified against the code base at commit `31cc403884d562231f7617afd77513f189a63ec8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDatasetIntegration

## Description
The observabilityadmin dataset integration is a SINGLETON resource: the Smithy docs for CreateDatasetIntegration say it "Creates a dataset integration for the caller's account in the current region" and "If a dataset integration already exists for the account, this operation fails with a ConflictException", and GetDatasetIntegration "Returns the dataset integration for the caller's account in the current region". AWS therefore gives that one per-account/per-region resource a FIXED ARN whose resource part is the hyphenated resource type plus the literal id of the account's single integration: arn:aws:observabilityadmin:<region>:<account-id>:dataset-integration/default. The emulator instead treats it as a minted-handle resource: services/service-com-amazonaws-observabilityadmin-observabilityadmin/src/state/dataset_integrations.rs declares DATASET_INTEGRATION_ARN_RESOURCE_PREFIX = "datasetintegration/" (unseparated) and mints a random per-create id (new_dataset_integration_id -> new_resource_id), and it words the two refusals in its own prose rather than AWS's. Five causes follow from that one module; all five must be closed.

Cause 1 of 5 — CreateDatasetIntegration mints a non-canonical ARN (fixture observabilityadmin-dataset-integration-lifecycle, step task#4).
AWS: Smithy CreateDatasetIntegration output member Arn (ResourceArn, required, pattern ^arn:aws([a-z0-9\-]+)?:([a-zA-Z0-9\-]+):([a-z0-9\-]+)?:([0-9]{12})?:(.+)$) — the model constrains only the generic ARN grammar, so the resource part is recorded behavior only: the recording shows AWS answering 201 with the resource part "dataset-integration/default", i.e. the hyphenated type token followed by the fixed id of the account's one integration. The ARN is stable across creates of the same account/region, since the account has exactly one integration.
Emulator: answers 201 but with a resource part of the form "datasetintegration/<32-hex uuid>" — the type token is unseparated and the id is freshly random per create.
Why: the ARN is the only handle GetDatasetIntegration, UpdateDatasetIntegration and DeleteDatasetIntegration take, and callers pin it in IAM policies and in CloudFormation/Terraform state. A client that recorded or hard-coded the account's dataset-integration ARN, or that derives it from account+region as AWS's fixed form permits, cannot address the emulator's resource at all; one that round-trips the emulator's ARN gets a value no AWS policy ever matches.
Fix: the ARN construction in the dataset-integration state module (the resource-prefix constant and the id minting that CreateDatasetIntegration's handler calls) must produce AWS's canonical singleton ARN rather than a hyphen-less type with a random id.

Cause 2 of 5 — GetDatasetIntegration 404s on the account's existing integration (fixture observabilityadmin-dataset-integration-lifecycle, step task#6; REPRESENTATIVE).
AWS: Smithy GetDatasetIntegration takes required input Arn (ResourceArn) and returns 200 with Arn, RoleArn, CreatedAt, UpdatedAt; ResourceNotFoundException (404) is for an ARN no record answers. A Get of the account's canonical dataset-integration ARN, right after the create that established it, returns 200 with that same Arn and the RoleArn the create was given.
Emulator: returns 404 ResourceNotFoundException with no Arn/RoleArn/CreatedAt/UpdatedAt, because the ARN index built in state/dataset_integrations.rs (resolve_dataset_integration_key / dataset_integration) only resolves the per-create random ARN of Cause 1 and nothing resolves the canonical dataset-integration/default ARN the caller legitimately holds.
Why: the whole read-after-write lifecycle is broken for any caller that addresses the resource by its documented account-level ARN: a create succeeds, yet every subsequent Get/Update/Delete reports the resource does not exist, so a provisioning tool loops creating-then-failing or declares the resource absent after it was made.
Fix: GetDatasetIntegration's lookup plus the ARN indexing in the dataset-integration state module — the stored handle must be the canonical ARN so the create's ARN and the ARN the caller reads with are the same string.

Cause 3 of 5 — ListDatasetIntegrations reports the same non-canonical ARN in its summaries (fixture observabilityadmin-dataset-integration-lifecycle, step task#7; also task#12).
AWS: Smithy ListDatasetIntegrations output DatasetIntegrationSummaries (required) of DatasetIntegrationSummary{Arn required, RoleArn, CreatedAt, UpdatedAt}. The listing reports the account's single integration under the same canonical ARN its create and its Get report, so a listing and a read never disagree.
Emulator: 200 with one summary whose Arn is the "datasetintegration/<uuid>" form; RoleArn matches. (The CreatedAt/UpdatedAt values were not asserted and are not part of this finding.)
Why: a client that lists integrations and then Gets/Deletes each by the listed Arn is handed a value AWS would never emit, and discovery-then-act flows and ARN-based policy generation produce wrong strings.
Fix: the summary projection in the dataset-integration state module (StoredDatasetIntegration::summary) inherits the record's ARN, so it is corrected by fixing the stored ARN — but it must be re-verified by this step, not assumed.

Cause 4 of 5 — ResourceNotFoundException message text is not AWS's sentence (fixture observabilityadmin-dataset-integration-lifecycle, step task#3; also task#10).
AWS: the model gives ResourceNotFoundException{Message, ResourceId, ResourceType} with no text, so the wording is recorded behavior only: the recording shows 404 with Message exactly "Dataset integration not found." — the whole sentence is FIXED text, terminated by a period, with no variable part (the requested ARN travels in ResourceId, not in the message).
Emulator: 404 with Message "Dataset integration not found" — the same fixed sentence with the terminating period dropped (DATASET_INTEGRATION_NOT_FOUND_MESSAGE in state/dataset_integrations.rs).
Why: the error message is part of the contract; clients, test suites and log-matching rules that assert on AWS's exact sentence fail against the emulator, and error text that differs from AWS trains users on wording AWS does not use.
Fix: the message constant for this refusal in the dataset-integration state module.

Cause 5 of 5 — ConflictException message for a second create is not AWS's sentence (fixture observabilityadmin-dataset-integration-lifecycle, step task#5).
AWS: ConflictException (409) is the modelled refusal for "a dataset integration already exists for the account"; the model states no text, so the wording is recorded behavior only: the recording shows 409 with Message exactly "Dataset integration already exists for this account." — again entirely fixed text with a terminating period and no values spliced in from the request or state.
Emulator: 409 (status correct) with Message "Only one dataset integration is allowed per account" — this crate's own quota-style phrasing (ONE_DATASET_INTEGRATION_PER_ACCOUNT_MESSAGE in state/dataset_integrations.rs), which describes a limit rather than the already-exists conflict AWS reports.
Why: a caller distinguishing "already exists, adopt it" from "quota exceeded, back off" by message text takes the wrong branch, and assertions on AWS's sentence fail.
Fix: the conflict message constant in the dataset-integration state module, used by CreateDatasetIntegration's handler.

Note on already-open issues: the three other replayed observabilityadmin divergences in this corpus are owned by open issues (telemetry-pipeline writes admitting unauthorized requests, and GetTelemetryPipeline's vended data-source name) and are deliberately NOT part of this bundle; none of those issues covers the dataset-integration surface.

## Evidence
All five causes replayed against the emulator from fixture observabilityadmin-dataset-integration-lifecycle (service token "observabilityadmin", bootstrapped).

Cause 1 (task#4, CreateDatasetIntegration, 201 -> 201): $.Arn expected 'arn:aws:observabilityadmin:us-west-2:000000000000:dataset-integration/default', got 'arn:aws:observabilityadmin:us-west-2:000000000000:datasetintegration/d72d562ff8ab470da7fe2feb36bb8ed3'. Divergence: the resource type token lost its hyphen and the fixed id 'default' was replaced by a per-create random id (the hex value itself is a per-run value, not a requirement).

Cause 2 (task#6, GetDatasetIntegration): status expected 200, got 404; $.Arn, $.RoleArn, $.CreatedAt and $.UpdatedAt all missing from the response (expected Arn 'arn:aws:...:dataset-integration/default' and the RoleArn supplied to the create). The Get names the canonical ARN of the integration the preceding create established.

Cause 3 (task#7 and task#12, ListDatasetIntegrations, 200 -> 200): $.DatasetIntegrationSummaries[0].Arn expected 'arn:aws:observabilityadmin:us-west-2:000000000000:dataset-integration/default', got 'arn:aws:observabilityadmin:us-west-2:000000000000:datasetintegration/d72d562ff8ab470da7fe2feb36bb8ed3'; RoleArn matched.

Cause 4 (task#3 and task#10, GetDatasetIntegration, 404 -> 404): $.Message expected 'Dataset integration not found.', got 'Dataset integration not found'. Status 404 and errortype ResourceNotFoundException are correct; only the fixed sentence's terminating period is missing.

Cause 5 (task#5, CreateDatasetIntegration, 409 -> 409): $.Message expected 'Dataset integration already exists for this account.', got 'Only one dataset integration is allowed per account'. Status 409 and the ConflictException classification are correct; the whole fixed sentence is different text.

Source lines for the emulator side: services/service-com-amazonaws-observabilityadmin-observabilityadmin/src/state/dataset_integrations.rs:42 (DATASET_INTEGRATION_ARN_RESOURCE_PREFIX = "datasetintegration/"), :53 (not-found message), :61-62 (conflict message), :118-133 (dataset_integration_arn / new_dataset_integration_id), :141-160 (ARN -> key resolution); src/ops/create_dataset_integration.rs:223-242; src/ops/get_dataset_integration.rs:174-190.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1), fixture observabilityadmin-dataset-integration-lifecycle.
2. Cause 4: POST /GetDatasetIntegration (step task#3) with the account's canonical dataset-integration ARN while no integration exists -> observe 404 with Message 'Dataset integration not found' instead of 'Dataset integration not found.' (also step task#10).
3. Cause 1: POST /CreateDatasetIntegration (step task#4) with a RoleArn -> observe 201 whose Arn is '...:datasetintegration/<random hex>' instead of '...:dataset-integration/default'.
4. Cause 5: POST /CreateDatasetIntegration again (step task#5) -> observe 409 with Message 'Only one dataset integration is allowed per account' instead of 'Dataset integration already exists for this account.'
5. Cause 2: POST /GetDatasetIntegration (step task#6) with Arn = 'arn:aws:observabilityadmin:<region>:<account>:dataset-integration/default' -> observe 404 ResourceNotFoundException instead of 200 carrying Arn, RoleArn, CreatedAt and UpdatedAt.
6. Cause 3: POST /ListDatasetIntegrations (step task#7, and again at task#12) -> observe DatasetIntegrationSummaries[0].Arn carrying the '...:datasetintegration/<random hex>' form instead of '...:dataset-integration/default'.
7. Re-replay all of fixture observabilityadmin-dataset-integration-lifecycle steps task#3, task#4, task#5, task#6, task#7, task#10 and task#12 to confirm every cause is closed.
