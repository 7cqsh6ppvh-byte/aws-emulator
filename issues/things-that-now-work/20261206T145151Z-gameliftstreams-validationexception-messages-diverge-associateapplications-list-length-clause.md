Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: gameliftstreams.associate-applications-over-fifty-identifiers-rejected gameliftstreams.revoke-stream-url-refuses-malformed-input-and-reports-unknown-url
Issue-Shape-Id: com.amazonaws.gameliftstreams#GameLiftStreams
Issue-Key: gameliftstreams.associate-applications-over-fifty-identifiers-rejected|run#27|AssertionError|assert message == (
Issue-Key: gameliftstreams.revoke-stream-url-refuses-malformed-input-and-reports-unknown-url|run#6|AssertionError|assert got == expected, f"RevokeStreamUrl {request!r} gave {got!r}, expected {expected!r}"
Issue-Commit: 9dea2fd3bb7ce599917fa3c1bf82f081292b023d

# gameliftstreams ValidationException messages diverge: AssociateApplications list-length clause echoes an element COUNT, and RevokeStreamUrl's StreamUrlIdentifier refusal uses the generic ARN-type wording

> _Note: this issue was identified against the code base at commit `9dea2fd3bb7ce599917fa3c1bf82f081292b023d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AssociateApplications, RevokeStreamUrl

## Description
Two independent root causes make the emulator's HTTP 400 ValidationException MESSAGE text differ from the message AWS returns for the same request. In both cases the status (400) and the error code (ValidationException) are already right; what diverges is the message, which is part of the contract and is the only machine-readable statement of which rule the request broke. BOTH causes must be closed before this issue is submitted; each names its own failing checks on its Traces line.

=== Cause 1 of 2: a list member's @length violation renders the offending value as an element COUNT instead of the collection itself ===
AWS: AssociateApplications refuses an ApplicationIdentifiers list longer than its modelled bound with ValidationException / HTTP 400 and the message "1 validation error detected: Value '[<the identifiers as sent, comma-and-space separated, in brackets>]' at 'applicationIdentifiers' failed to satisfy constraint: Member must have length less than or equal to 50". Fixed text: the "1 validation error detected: Value '" envelope, "' at '", "' failed to satisfy constraint: Member must have length less than or equal to " and the bound 50 the model states. Variable parts: the echoed COLLECTION VALUE taken from the request and the lowerCamel member path. Smithy: AssociateApplications.ApplicationIdentifiers -> com.amazonaws.gameliftstreams#Identifiers, @required, @length min 1 max 50; the operation models ValidationException httpError 400. (The specific identifier strings in any one run are request values, not part of the template.)
Emulator: answers 400 / ValidationException with "1 validation error detected: Value '51 items' at 'applicationIdentifiers' failed to satisfy constraint: Member must have length less than or equal to 50" — the count phrase "<n> items" sits where AWS echoes the value that was sent.
Why: the clause no longer quotes what the caller sent, so a client, test or support tool cannot tell from the message WHICH value was rejected, and any assertion on the AWS sentence fails on a refusal that is otherwise correct.
Fix: the collection-length path of the shared constraint-violation renderer — vendor/smithy-schema-server/src/constraints.rs, ValidatingSerializer::walk_list (and its walk_map twin), which passes format!("{index} items") as the displayed value into check_collection_length. Render the collection in the bracketed form AWS echoes, keeping the existing value-elision bound. NOTE: this is the SAME root cause as Cause 2 of the open wire issue 20261127T120935Z-gameliftstreams-validationexception-bodies-diverge-from-aws-raw-pattern.md (recorded there for DisassociateApplications' min-length case, '0 items' vs '[]'); it is filed here because that issue carries no behavioral replay key for this check, and this check additionally pins the MAX-length (51 identifiers) direction of the same renderer. Closing one should close the other, and this check must be replayed to confirm it.
Traces: gameliftstreams.associate-applications-over-fifty-identifiers-rejected.

=== Cause 2 of 2: RevokeStreamUrl refuses a StreamUrlIdentifier that is not a stream-URL ARN with the generic resource-ARN wording instead of the service's stream-URL wording ===
AWS: RevokeStreamUrl's StreamUrlIdentifier accepts a stream URL ID or a stream URL ARN (Smithy: StreamUrlIdentifier -> com.amazonaws.gameliftstreams#Identifier, @httpLabel, @required, @length 1..128, @pattern "^(^[a-zA-Z0-9-]+$)|(^arn:aws:gameliftstreams:([^:<LF>]*):([0-9]{12}):([^:<LF>]*)$)$"; doc: "Specify a stream URL ID or Amazon Resource Name (ARN). Example ARN: arn:aws:gameliftstreams:us-west-2:111122223333:streamurl/sg-1AB2C3De4/su-1AB2C3De4"; operation models ValidationException httpError 400). A value that satisfies the shape's @pattern but is an ARN of some OTHER resource type (e.g. a streamgroup ARN) passes shape validation and is refused by the handler with ValidationException / HTTP 400 and the message "StreamUrlIdentifier is not a valid stream URL ARN" — recorded behavior; the whole sentence is fixed text, with the member name StreamUrlIdentifier as the model spells it and NO surrounding quotes, and no "(Internal ID: ...)" suffix. The sibling Identifier label of the same operation is refused as "'Identifier' is not a valid resource ARN of type 'streamgroup'", which the emulator already matches — so the divergence is specific to the stream-URL member's wording, not to the ARN-type check as a whole.
Emulator: answers 400 / ValidationException with "'StreamUrlIdentifier' is not a valid resource ARN of type 'streamurl'" — the member name quoted and the generic "...is not a valid resource ARN of type '<arn resource segment>'" template, where AWS words it "<Member> is not a valid stream URL ARN".
Why: a client or test that matches the documented sentence does not match the emulator's, and the leaked internal ARN-segment token 'streamurl' appears in user-facing text AWS never puts there; the refusal is indistinguishable from the stream-group label's refusal except by substring, so error-routing on the message misclassifies it.
Fix: the stream-URL refusal wording — services/service-com-amazonaws-gameliftstreams-gameliftstreams/src/state.rs, invalid_resource_arn (lines 511-522; message built at line 520) as called from services/service-com-amazonaws-gameliftstreams-gameliftstreams/src/ops/revoke_stream_url.rs lines 198-204 with STREAM_URL_IDENTIFIER_MEMBER / STREAM_URL_RESOURCE. Give the stream-URL resource class its own message builder beside the generic one (as this module already does for stream_url_not_found), keeping the generic template for streamgroup/application/streamsession, and keep it free of the internal-id suffix.
Traces: gameliftstreams.revoke-stream-url-refuses-malformed-input-and-reports-unknown-url (the check's later cases — the RevocationMode enum refusal and the ResourceNotFoundException "Stream URL not found" — are not reached because this assertion stops the check first; re-replay it after the fix so they are graded too).

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 61/74 passed (82.4%), gameliftstreams 61/72 (85%), bootstrap_signal=false (the emulator is up and serving gameliftstreams).

Cause 1 — [mismatch] gameliftstreams.associate-applications-over-fifty-identifiers-rejected
  request: AssociateApplications(Identifier=<a live stream group id>, ApplicationIdentifiers=[51 well-formed application ids])
  code: ValidationException (correct), status 400 (correct)
  expected Message: "1 validation error detected: Value '[<the 51 identifiers, comma-separated>]' at 'applicationIdentifiers' failed to satisfy constraint: Member must have length less than or equal to 50"
  actual Message:   "1 validation error detected: Value '51 items' at 'applicationIdentifiers' failed to satisfy constraint: Member must have length less than or equal to 50"
  assertion: check_gameliftstreams_associate_applications_over_fifty_identifiers_rejected.py line 184 — AssertionError: 51 identifiers: message was "...Value '51 items' at 'applicationIdentifiers'..."
  source: vendor/smithy-schema-server/src/constraints.rs — check_collection_length is handed format!("{index} items") as the displayed value
  model: AssociateApplications.ApplicationIdentifiers -> Identifiers, required, @length 1..50; errors include ValidationException (400)

Cause 2 — [mismatch] gameliftstreams.revoke-stream-url-refuses-malformed-input-and-reports-unknown-url
  request: RevokeStreamUrl(Identifier=<stream group id>, StreamUrlIdentifier=<an ARN of type streamgroup>, RevocationMode='REVOKE_URL')
  got:      ('ValidationException', "'StreamUrlIdentifier' is not a valid resource ARN of type 'streamurl'")
  expected: ('ValidationException', 'StreamUrlIdentifier is not a valid stream URL ARN')
  assertion: check_gameliftstreams_revoke_stream_url_refuses_malformed_input_and_reports_unknown_url.py line 126
  the same check's preceding case — Identifier=<an application ARN> -> ('ValidationException', "'Identifier' is not a valid resource ARN of type 'streamgroup'") — PASSED, so only the stream-URL member's wording diverges
  source: services/service-com-amazonaws-gameliftstreams-gameliftstreams/src/state.rs:520 — format!("'{member}' is not a valid resource ARN of type '{resource_type}'"), reached from src/ops/revoke_stream_url.rs:198
  model: RevokeStreamUrl POST /streamgroups/{Identifier}/streamurls/{StreamUrlIdentifier}/revoke, 204 on success; StreamUrlIdentifier -> Identifier @length 1..128 @pattern as quoted; ValidationException httpError 400

## Steps to Reproduce
Boot the emulator and point a gameliftstreams client (or plain HTTP) at it.

Cause 1: create an application and a stream group, wait for READY/ACTIVE, then POST /streamgroups/<group id>/associations with {"ApplicationIdentifiers": [ ...51 well-formed application ids... ]}. Read Error.Message: the emulator echoes '51 items' where AWS echoes the bracketed list of identifiers that was sent. (The mirror case is already recorded for DisassociateApplications with an empty list: '0 items' vs '[]'.)

Cause 2: create a stream group, wait for ACTIVE, then POST /streamgroups/<group id>/streamurls/<the group's OWN ARN>/revoke with {"RevocationMode":"REVOKE_URL"}. The emulator answers 400 ValidationException "'StreamUrlIdentifier' is not a valid resource ARN of type 'streamurl'"; AWS answers 400 ValidationException "StreamUrlIdentifier is not a valid stream URL ARN". For the control, POST /streamgroups/<an application ARN>/streamurls/su-6HJ3K9Lm2/revoke, which already matches AWS.

Or re-replay the checks named in trace_ids.
