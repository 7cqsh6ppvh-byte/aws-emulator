Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: personalize-events.put-actions-wrong-dataset-type-rejected
Issue-Shape-Id: com.amazonaws.personalizeevents#AmazonPersonalizeEvents
Issue-Key: personalize-events.put-actions-wrong-dataset-type-rejected|run#8|AssertionError|assert "not a valid ACTIONS dataset" in error["Message"], (
Issue-Commit: f2780b0dcdb9a8eb6c3786c18efbced22816a686

# PutActions wrong-dataset-type refusal answers the generic "Invalid datasetArn" instead of AWS's message naming the dataset as not a valid ACTIONS dataset

> _Note: this issue was identified against the code base at commit `f2780b0dcdb9a8eb6c3786c18efbced22816a686`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutActions

## Description
REOPENS 20261127T103836Z-personalize-events-refuses-a-wrong-dataset-type-putusers.md: its fix left the call refused. That issue's fix replaced the per-operation dataset-type-mismatch message with one fixed string and, as its own Fix section directed, applied it to "PutUsers, PutItems and any other operation sharing the same guard". PutActions shares that guard, so PutActions now answers the PutUsers/PutItems wording for a fault whose AWS wording is different. This issue carries 1 cause.

Cause 1 of 1: PutActions against a dataset ARN whose datasetType is not Actions is refused with the wrong message.

AWS: Smithy (services/service-com-amazonaws-personalizeevents-amazonpersonalizeevents/smithy-model/com-amazonaws-personalizeevents-amazonpersonalizeevents.json): PutActions POST /actions, success code 200; input datasetArn required, target Arn (@length 0..256, @pattern ^arn:([a-z\d-]+):personalize:.*:.*:.+$), documented as "The Amazon Resource Name (ARN) of the Actions dataset you are adding the action or actions to"; input actions required, ActionList @length 1..10; modeled errors InvalidInputException (errorKind client, httpError 400), ResourceInUseException (409), ResourceNotFoundException (404). InvalidInputException's doc is "Provide a valid value for the field or parameter." The model does not state the message text, so for the wording this is recorded behavior only: the recorded behavior is that PutActions with an ARN resolving to an ACTIVE dataset of another type (an Items dataset) is refused with HTTP 400 / InvalidInputException whose Message contains the fixed text "not a valid ACTIONS dataset" — i.e. AWS's PutActions refusal identifies the offending dataset and the dataset type the operation requires, rather than naming only the input member. The fixed part of that message is the clause "not a valid ACTIONS dataset", in which "ACTIONS" is the upper-cased dataset type PutActions ingests (constant for this operation); the variable part is the dataset identity taken from the request's datasetArn. Hypothesis: the full sentence is of the form "<datasetArn> is not a valid ACTIONS dataset." — only the quoted clause is recorded, so the clause is the requirement and no single run's ARN, region, account id or dataset-group name is part of it.

Emulator: answers HTTP 400 with the right error class (InvalidInputException) but Message = "Invalid datasetArn" — all fixed text, naming only the input member, with nothing from the request in it. Replay detail: AssertionError: expected a dataset-type-mismatch message, got 'Invalid datasetArn'. The guard is the dataset-type comparison shared by all three metadata puts, which returns one constant for both "ARN resolves to no dataset" and "ARN resolves to a dataset of another type", for Items, Users and Actions alike.

Why: the message is the only part of this refusal that distinguishes "you pointed PutActions at the wrong kind of dataset" from "that datasetArn is not usable at all" — the status (400) and error code (InvalidInputException) are identical for both. A client that branches on AWS's wording (user-facing error mapping, log assertions, ingestion pipelines that re-resolve the Actions dataset ARN and retry, tests recorded against AWS) never matches the emulator's text, so the mis-targeted-dataset condition is reported as an unknown input error and the caller is given no indication that the ARN is valid but of the wrong type.

Fix: the dataset-type mismatch branch of the metadata-put guard in the personalize-events service crate's state module, and the message it renders through PutActions' InvalidInputException. The guard must stop treating the Actions dataset-type mismatch as the same field-level refusal as PutUsers/PutItems: PutActions needs its own message carrying the clause "not a valid ACTIONS dataset" with the request's datasetArn interpolated, while PutUsers/PutItems keep the fixed "Invalid datasetArn" that the earlier wire issue established, and the unresolvable-ARN case keeps "Invalid datasetArn" for all three. HTTP 400 and the InvalidInputException class are already correct and must not change, and PutActions against the matching ACTIVE Actions dataset must still answer HTTP 200 with an empty body (the check's positive control).

Traces: behavioral check personalize-events.put-actions-wrong-dataset-type-rejected. Code citations: services/service-com-amazonaws-personalizeevents-amazonpersonalizeevents/src/state.rs lines 587-591 (the dataset_type != records_type branch returning the shared constant) and line 502 (INVALID_DATASET_ARN_MESSAGE); services/service-com-amazonaws-personalizeevents-amazonpersonalizeevents/src/ops/put_actions.rs lines 189-210 (PutActions maps MetadataPutError::InvalidInput straight onto InvalidInputException) and lines 10-14 (the handler doc that asserts both faults are the same refusal).

## Evidence
Behavioral suite simparity-behavioral-aws-v1: 23/24 passed, 1 mismatched. Service personalize-events 23/24 (96%), 1 failed.

Failing check [mismatch] personalize-events.put-actions-wrong-dataset-type-rejected:
  File "check_personalize_events_put_actions_wrong_dataset_type_rejected.py", line 50, in run
    assert "not a valid ACTIONS dataset" in error["Message"]
  AssertionError: expected a dataset-type-mismatch message, got 'Invalid datasetArn'

The check first asserts error["Code"] == "InvalidInputException" (this passes — the class and the 400 are correct) and then asserts the Message carries the dataset-type-mismatch clause (this fails).

Expected (AWS, per the recorded check): HTTP 400, InvalidInputException, Message containing the fixed clause "not a valid ACTIONS dataset" with the request's datasetArn as its variable part.
Actual (emulator): HTTP 400, InvalidInputException, Message exactly "Invalid datasetArn".

Model evidence (Smithy, com-amazonaws-personalizeevents-amazonpersonalizeevents.json):
  PutActions: POST /actions, code 200; input datasetArn (required, Arn, length 0..256, pattern ^arn:([a-z\d-]+):personalize:.*:.*:.+$ — doc "The Amazon Resource Name (ARN) of the Actions dataset you are adding the action or actions to."), actions (required, ActionList, length 1..10); errors InvalidInputException (client, 400), ResourceInUseException (409), ResourceNotFoundException (404).

Emulator source:
  services/.../src/state.rs:502  pub const INVALID_DATASET_ARN_MESSAGE: &str = "Invalid datasetArn";
  services/.../src/state.rs:587-591  if dataset.dataset_type != Some(records_type) { return Err(MetadataPutError::InvalidInput(INVALID_DATASET_ARN_MESSAGE.to_string())); }
  — one constant for all of MetadataKind::{Items,Users,Actions} and for the unresolvable-ARN case at lines 577-579.

Related already-filed issues (neither covers this): the fixed 20261127T103836Z-personalize-events-refuses-a-wrong-dataset-type-putusers.md established "Invalid datasetArn" for PutUsers/PutItems and directed it onto every operation sharing the guard; the fixed 20261022T000100Z-personalize-events-accepts-a-metadata-put-against-a-dataset-of-another-type.md made the mismatch refused at all.

## Steps to Reproduce
1. personalize.CreateDatasetGroup(name="sim2real-pevt-dsg-shared"); poll DescribeDatasetGroup until status == ACTIVE.
2. personalize.CreateSchema for an Items record (fields ITEM_ID string, PRICE [null,float]) and for an Actions record (fields ACTION_ID string, ACTION_TYPE string categorical, VALUE [null,long]).
3. personalize.CreateDataset(datasetGroupArn=<group>, datasetType="Items", schemaArn=<items schema>) and personalize.CreateDataset(datasetGroupArn=<group>, datasetType="Actions", schemaArn=<actions schema>); poll DescribeDataset on both until status == ACTIVE.
4. personalize-events.PutActions(datasetArn=<the ITEMS dataset ARN>, actions=[{"actionId":"action-1","properties":"{\"actionType\":\"click\",\"value\":100}"}]).
   Expect: HTTP 400, Code InvalidInputException, Message containing "not a valid ACTIONS dataset" (with the submitted datasetArn as its variable part).
   Observed: HTTP 400, Code InvalidInputException, Message exactly "Invalid datasetArn".
5. Regression guard (passes today, must keep passing): personalize-events.PutActions(datasetArn=<the ACTIONS dataset ARN>, actions=[... same record ...]) -> HTTP 200, empty body.
6. Regression guard for the earlier wire fix: PutUsers against a non-Users ARN and PutItems against a non-Items ARN must still answer HTTP 400 with Message exactly "Invalid datasetArn", and any of the three with an ARN resolving to no dataset must also answer "Invalid datasetArn".

Replay: run the behavioral suite and confirm check personalize-events.put-actions-wrong-dataset-type-rejected passes.
