Issue-Source: trace-sweep-divergence
Issue-Trace: cloudfront-cfoac-oac-and-distribution-id-crossover
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudfront-cfoac-oac-and-distribution-id-crossover cloudfront-field-level-encryption-profile-config-get-and-not-found
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront|GetOriginAccessControl|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Key: cloudfront|GetFieldLevelEncryptionProfileConfig|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Commit: c8d8a2c644c78aaf475a145037951b89bf0d95b6

# OriginAccessControl and FLE-profile-config reads word a malformed id as absent

> _Note: this issue was identified against the code base at commit `c8d8a2c644c78aaf475a145037951b89bf0d95b6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetOriginAccessControl

## Description
TWO net-new wire causes, one shared fault: on two single-resource read routes the emulator reports a request whose identifier is not in the resource's id form as an ABSENT RESOURCE, where AWS refuses the identifier itself with the fixed sentence 'Id format is invalid'. Both clusters are reported unowned (owned_by empty, stub_path empty). This is the opposite direction of the open issue 20261201T064113Z-cloudfront-selects-the-id-format-refusal-and-the.md, which covers GetAnycastIpList and four field-level-encryption GET/DELETE routes and carries their replay keys only - neither of the two routes below appears in it. The resolved issues 20261109T120741Z-cloudfront-field-level-encryption-lookups-report-the-resource.md, 20261114T142904Z-cloudfront-reopens-field-level-encryption-lookups-report-the.md, 20261124T141512Z-cloudfront-field-level-encryption-not-found-refusals-carry.md and 20261125T151601Z-cloudfront-field-level-encryption-reads-and-deletes-answer.md describe this same inversion but are in the resolved folder and cover nothing, so these two routes are a live regression. TWO causes must be closed before submitting.

Cause 1 of 2: GetOriginAccessControl reports an id that is not in the origin-access-control id form as an absent origin access control.
AWS: HTTP 404 with Error.Message 'Id format is invalid'. Smithy (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json): GetOriginAccessControl is GET /2020-05-31/origin-access-control/{Id}, success code 200, input Id @required @httpLabel; modeled errors are AccessDenied (403) and NoSuchOriginAccessControl (404). The model constrains the id's form in no way and names no malformed-id error, so this is recorded behavior only: for an identifier belonging to another resource kind (the fixture crosses a distribution id onto the OAC read route) AWS answers 404 whose message states that the id's FORMAT is invalid rather than that the OAC does not exist. Message anatomy: 'Id format is invalid' is fixed text in full - no id, name, limit or member name is interpolated, so reproducing the sentence verbatim is the whole requirement. The status (404) and the ErrorResponse envelope did not diverge; only Error.Message did.
Emulator: answers 404 with Error.Message 'The specified origin access control does not exist.' - the absent-resource sentence for a request AWS refuses on the identifier's form.
Why: the two sentences drive opposite client behavior. 'Id format is invalid' says the caller's own id handling is broken and the request can never succeed as written; the absent-resource sentence says the OAC is gone, so create-if-absent logic creates a duplicate OAC for an id it can never address and idempotent teardown that matches the not-found wording silently swallows a request it never performed. Tests and scripts that branch on the message text take the wrong branch.
Fix: GetOriginAccessControl's request validation in the cloudfront origin-access-control component (GET /2020-05-31/origin-access-control/{Id}) - apply the id-form predicate ahead of the state lookup and emit the fixed 'Id format is invalid' sentence, keeping 'The specified origin access control does not exist.' for a WELL-FORMED id that names no OAC, so both branches stay separately decidable.
Traces: cloudfront-cfoac-oac-and-distribution-id-crossover#task#3.

Cause 2 of 2: GetFieldLevelEncryptionProfileConfig has the same inversion on the FLE-profile config read route.
AWS: HTTP 404 with Error.Message 'Id format is invalid'. Smithy: GetFieldLevelEncryptionProfileConfig is GET /2020-05-31/field-level-encryption-profile/{Id}/config, success code 200, input Id @required @httpLabel; modeled errors AccessDenied (403) and NoSuchFieldLevelEncryptionProfile (404). Recorded behavior only for the form refusal: for the identifier the fixture sends, AWS's 404 carries the malformed-id sentence, which is fixed text in full with nothing templated from the request or from state. Status and envelope agree; only Error.Message diverges.
Emulator: answers 404 with Error.Message 'The specified field level encryption profile does not exist.'
Why: as cause 1 - a caller is told the profile is missing when its id is unusable, so provisioning retries and idempotent teardown both take the wrong branch, and no read can tell the two conditions apart.
Fix: GetFieldLevelEncryptionProfileConfig's request validation in the cloudfront field-level-encryption component - select the form refusal before the state lookup on this route, keeping the profile's own absent-resource sentence for a well-formed but unknown id. Note that the sibling FLE routes are pinned the OTHER way by open issue 20261201T064113Z (they must answer the absent-resource sentence, not the malformed-id one), so the two branches must be fixed as a decision, not swapped wholesale; re-replay both this route and the routes named in that issue.
Traces: cloudfront-field-level-encryption-profile-config-get-and-not-found#task#4.

The specific identifiers the fixtures send are per-run values and are not requirements; the requirements are the status, the error code and the fixed sentence of each error class, and that the form refusal is chosen before the state lookup on these two routes.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true (/__admin/health 200, data listener accepts), 205 fixtures replayed, 1442 steps, 1369 passed, 73 mismatched, 59 diverged steps, 31 divergence clusters (all cloudfront), score 94.9%. Both clusters below are reported with stub_path empty and owned_by empty.

Cause 1 - fixture cloudfront-cfoac-oac-and-distribution-id-crossover, step task#3, GetOriginAccessControl (404 -> 404; 1 affected step):
  expected: $.ErrorResponse.Error.Message 'Id format is invalid'
  actual:   $.ErrorResponse.Error.Message 'The specified origin access control does not exist.'
  divergence_key: service=cloudfront|GetOriginAccessControl|status=404->404|keys=$.ErrorResponse.Error.Message

Cause 2 - fixture cloudfront-field-level-encryption-profile-config-get-and-not-found, step task#4, GetFieldLevelEncryptionProfileConfig (404 -> 404; 1 affected step):
  expected: $.ErrorResponse.Error.Message 'Id format is invalid'
  actual:   $.ErrorResponse.Error.Message 'The specified field level encryption profile does not exist.'
  divergence_key: service=cloudfront|GetFieldLevelEncryptionProfileConfig|status=404->404|keys=$.ErrorResponse.Error.Message

Model evidence (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json):
  GetOriginAccessControl - GET /2020-05-31/origin-access-control/{Id}, code 200; input Id @required @httpLabel (plain string, no @pattern/@length); errors AccessDenied(403), NoSuchOriginAccessControl(404).
  GetFieldLevelEncryptionProfileConfig - GET /2020-05-31/field-level-encryption-profile/{Id}/config, code 200; input Id @required @httpLabel; errors AccessDenied(403), NoSuchFieldLevelEncryptionProfile(404).
Neither route models a malformed-identifier error, so the 'Id format is invalid' refusal is recorded behavior only - but it is what AWS answered for these requests, and on both routes the emulator agrees on status and error envelope and diverges only in Error.Message.

Message anatomy: both sentences quoted above are FIXED text in full for their error class - no id, name, value, limit or member name from the request or from state is interpolated into either, so they are reproducible verbatim and no recorded id is part of the requirement.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from that checkout; replay the wire corpus with replay_wire_corpus (trace set simparity-wire-aws-v1).
2. Cause 1: replay fixture cloudfront-cfoac-oac-and-distribution-id-crossover to step task#3 - GET /2020-05-31/origin-access-control/{Id} with the identifier of another resource kind (the fixture reuses a distribution id). Expected 404 with Error.Message 'Id format is invalid'; observed 404 with 'The specified origin access control does not exist.'
3. Positive control for cause 1: GET the same route with a WELL-FORMED origin-access-control id that names no OAC - that must keep answering 404 NoSuchOriginAccessControl with 'The specified origin access control does not exist.'
4. Cause 2: replay fixture cloudfront-field-level-encryption-profile-config-get-and-not-found to step task#4 - GET /2020-05-31/field-level-encryption-profile/{Id}/config with the fixture's identifier. Expected 404 with 'Id format is invalid'; observed 404 with 'The specified field level encryption profile does not exist.'
5. Positive control for cause 2: a well-formed but unknown FLE profile id must still answer the profile's absent-resource sentence, and the routes named in open issue 20261201T064113Z (GetFieldLevelEncryptionConfig, GetFieldLevelEncryptionProfile, DeleteFieldLevelEncryptionConfig, DeleteFieldLevelEncryptionProfile, GetAnycastIpList) must not regress.
6. Confirm the modeled contract with smithy_query(query='operation', operation='GetOriginAccessControl,GetFieldLevelEncryptionProfileConfig', model_path='services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json').
7. Re-replay both steps (cloudfront-cfoac-oac-and-distribution-id-crossover#task#3 and cloudfront-field-level-encryption-profile-config-get-and-not-found#task#4); both causes must close before submitting.

## Resolution

Both causes are SERVED by the code base this branch forked from — it has drifted past the commit
this issue was filed against (`c8d8a2c`) — and both are now pinned by a suite. The replay of the
two fixtures passes end to end (12 of 12 steps) and both of this issue's keys are reported
`fixed`.

The rule both routes already keep: an operation addressed by a single resource identifier whose
model serves ONE not-found code and no argument error decides its MESSAGE from whether the
submitted value could ever have named a resource of the ADDRESSED kind, before it resolves it — a
value that could is carried through to the store and the resource the account holds none of under
it is reported ABSENT, while a value written in no form an identifier of that kind is issued in, or
one naming a record this account really holds of another kind of the same mint, is the identifier
the route reports it cannot READ. The one admission rule each kind's routes share words both
sentences (`state::unresolved_origin_access_control_id` for cause 1, over the identifier alphabet
and the records; `state::unresolved_field_level_encryption_profile_id` over
`state::unresolved_field_level_encryption_profile` for cause 2, over the namespace a value of that
alphabet claims and the records), called from `src/ops/get_origin_access_control.rs` and
`src/ops/get_field_level_encryption_profile_config.rs` beside their siblings.

What was missing was a check that the two routes this issue names cannot drift apart from their own
kind's contract again — the regression it reports is one of them wording a class of value the way
the OTHER kind would. That is now pinned by
`tests/all/control_read_and_profile_document_read_decide_the_sentence.rs`, which drives the control's
resource read and the profile's configuration read side by side over one table spanning the class
(the kind a crossed identifier was really issued for, including each addressed kind's own live
identifier, which its own route still serves; the leading character; the width above, at and below
the issued width; and the forms written outside the identifier alphabet) and states, per row, what
BOTH routes owe it — so the rows where the two kinds read different amounts of the value pin both
answers at once, neither sentence may swallow the other, no refusal echoes the submitted value, and
every live resource is still served at its own identifier afterwards at the version token its
create published.
