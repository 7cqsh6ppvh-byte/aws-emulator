Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: devops-agent.create-asset-file-on-occupied-skill-path-rejected devops-agent.create-asset-file-rejects-text-over-length-limit devops-agent.delete-asset-file-rejected-for-unknown-asset-in-live-space devops-agent.delete-asset-file-unknown-path-in-skill-rejected-files-kept
Issue-Shape-Id: com.amazonaws.devopsagent#DevOpsAgent
Issue-Key: devops-agent.create-asset-file-on-occupied-skill-path-rejected|run#14|AssertionError|assert got == (
Issue-Key: devops-agent.create-asset-file-rejects-text-over-length-limit|run#15|AssertionError|assert got == expected, f"over-limit text: expected {expected!r}, got {got!r}"
Issue-Key: devops-agent.delete-asset-file-rejected-for-unknown-asset-in-live-space|run#16|AssertionError|assert gone == ("ResourceNotFoundException", "Resource not found: runbook.md", 404), (
Issue-Key: devops-agent.delete-asset-file-unknown-path-in-skill-rejected-files-kept|run#10|AssertionError|assert (code, status) == ("ValidationException", 400), f"delete of a path the skill does not hold: {refused!r}"
Issue-Commit: 21878ac8963129bd383fa6d9fcaa6e9ae73044bc

# devops-agent asset-file errors: 4 net-new causes — CreateAssetFile duplicate-path and over-length use the wrong error class, GetAssetFile/DeleteAssetFile not-found are mis-worded and mis-classed

> _Note: this issue was identified against the code base at commit `21878ac8963129bd383fa6d9fcaa6e9ae73044bc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateAssetFile, GetAssetFile, DeleteAssetFile

## Description
Four net-new behavioral causes in the devops-agent asset-file surface. Each is a separate refusal path on a separate operation and a fixer must close ALL FOUR before submitting. They all show the same family of fault — the emulator picks its own error class and its own message wording for asset-file refusals — but each needs its own fix site.

Related but NOT covering issues: 20261127T212020Z-devops-agent-delete-operations-refuse-live-resources-and.md (DeleteAssetFile refusing a file that EXISTS; cause 4 here is the opposite input, a path the asset does NOT hold, and is about the error class chosen for it), 20261127T212020Z-devops-agent-range-constraint-validationexception-omits-fieldlist-and.md (@range violations only; cause 2 here is an @length violation on a body member and the wrong exception shape entirely), and 20261127T091917Z-devops-agent-9-net-new-causes-non-uuid.md (asset/space id forms and UpdateAssetFile writes). None of them carries these replay keys.

=== Cause 1 of 4: CreateAssetFile on a path the asset already holds answers ConflictException (409) instead of ValidationException (400) ===
AWS: Smithy: CreateAssetFile POST /asset/agent-space/{agentSpaceId}/assets/{assetId}/files/{path+} -> 201; modeled errors include BOTH ValidationException (errorKind client, httpError 400, httpErrorDefaulted) and ConflictException (client, 409). Recorded behavior: re-creating a path the asset already holds is refused with code ValidationException and the message "File '<path>' already exists. Use UpdateAssetFile to replace its contents." — fixed text "File '", "' already exists. Use UpdateAssetFile to replace its contents.", with <path> taken verbatim from the request's {path+} label. When the occupied path is the skill's entry-point file the recording shows the variant "File '<path>' already exists on this skill. Use UpdateAssetFile to replace its contents." (fixed text "' already exists on this skill. Use UpdateAssetFile to replace its contents."). AWS does not name the asset id in either message.
Emulator: answers code ConflictException with the message "A file already exists at <path> in asset <assetId>" — a different error class (409, not 400), a different message template, and it leaks the asset id into the text.
Why: a client that branches on ValidationException to fall back to UpdateAssetFile (the remedy AWS's own message names) never takes that branch; it sees a retryable-looking conflict instead, and SDK/user code matching AWS's text does not recognize the emulator's. The two messages also differ for the skill entry file, which AWS distinguishes and the emulator does not.
Fix: the duplicate-path refusal in the CreateAssetFile handler (services/service-com-amazonaws-devopsagent-devopsagent/src/ops/create_asset_file.rs) and the error it raises — return ValidationException/400 with the two message templates above, selecting the "on this skill" variant for the skill's entry-point file, and stop including the asset id.
Traces: devops-agent.create-asset-file-on-occupied-skill-path-rejected.

=== Cause 2 of 4: CreateAssetFile over the content @length limit answers ContentSizeExceededException (413) instead of the ValidationException length message ===
AWS: Smithy: CreateAssetFile input content -> AssetFileBody, a union whose `text` member (AssetFileText) carries @length max 6291456 and whose `bytes` member carries the same max; ValidationException (client, 400) is modeled on the operation, as is ContentSizeExceededException (client, 413, doc: "thrown when the content size exceeds the allowed limit"). Recorded behavior: text one character over the modeled maximum is refused with code ValidationException and the standard constraint message "<N> validation error detected. Value with length <submitted length> at '/content/text' failed to satisfy constraint: Member must have length less than or equal to <max>" — fixed text " validation error detected. " (period after "detected"), "Value with length ", " at '", "' failed to satisfy constraint: Member must have length less than or equal to "; variable parts are N (the number of violations), the submitted value's length, the member's JSON pointer '/content/text', and the modeled maximum read off the model (6291456). A modeled @length violation on an input member is a validation error, not a content-size error.
Emulator: answers code ContentSizeExceededException with the message "The content exceeds the maximum size of 6291456 bytes for one asset" — the 413 class and an entirely different, non-constraint message; no member pointer, no submitted length, and (per the related open issue above) no fieldList.
Why: a client that classifies modeled input-constraint violations as ValidationException (and reads the member pointer out of the message or fieldList to point a user at the offending field) sees an unrelated 413 size error, so the offending member is unidentifiable and retry/backoff logic keyed on error class behaves differently than against AWS.
Fix: the input-constraint validation stage for CreateAssetFile's `content` union member in the devops-agent service crate (the validate step of the request walk feeding services/service-com-amazonaws-devopsagent-devopsagent/src/ops/create_asset_file.rs) — enforce AssetFileBody's modeled @length as a ValidationException with the pointer '/content/text' (and '/content/bytes' for the blob variant), and reserve ContentSizeExceededException for the size limits the model does not express as @length.
Traces: devops-agent.create-asset-file-rejects-text-over-length-limit.

=== Cause 3 of 4: GetAssetFile for a path the asset does not hold uses the wrong not-found message wording ===
AWS: Smithy: GetAssetFile GET .../assets/{assetId}/files/{path+} -> 200; ResourceNotFoundException is modeled (client, 404) with a required `message` documented as "Detailed error message describing which resource was not found". Recorded behavior: reading a path that was just deleted is refused 404 ResourceNotFoundException with the message "Resource not found: <path>" — fixed text "Resource not found: " plus the path taken from the request's {path+} label.
Emulator: the status (404) and the code (ResourceNotFoundException) are right, but the message reads "Asset file not found: <path>" — a different fixed prefix.
Why: a client, test or operator matching AWS's not-found text for an asset file does not recognize the emulator's, and the emulator's wording is inconsistent with the per-resource prefixes it already uses elsewhere ("Asset not found: <assetId>" for an unknown asset is correct in the same replay).
Fix: the not-found message for a missing file path in the GetAssetFile handler (services/service-com-amazonaws-devopsagent-devopsagent/src/ops/get_asset_file.rs) — emit "Resource not found: <path>" with the requested path.
Traces: devops-agent.delete-asset-file-rejected-for-unknown-asset-in-live-space.

=== Cause 4 of 4: DeleteAssetFile for a path the asset does not hold answers 404 ResourceNotFoundException instead of 400 ValidationException ===
AWS: Smithy: DeleteAssetFile DELETE .../assets/{assetId}/files/{path+} -> 200 with an empty body, @idempotent; modeled errors include ValidationException (client, 400, httpErrorDefaulted) and ResourceNotFoundException (client, 404). Recorded behavior: a delete naming a path the asset does not hold — whether never created, or already deleted by a previous successful delete — is refused with HTTP 400 and code ValidationException, and a message whose fixed parts begin "Path '<path>' not found" and end " for DELETE", with <path> taken from the request's {path+} label. (By contrast, a delete naming an asset id the space does not hold IS the 404 ResourceNotFoundException "Asset not found: <assetId>", which the emulator already gets right.) AWS therefore distinguishes an unknown ASSET (404) from an unknown PATH within a known asset (400).
Emulator: answers HTTP 404 with code ResourceNotFoundException and the message "Asset file not found: <path>" for the unknown path — the wrong status class, the wrong error code and the wrong message template, and it makes an unknown path indistinguishable from an unknown asset.
Why: a client that treats 404/ResourceNotFoundException on an @idempotent delete as "already gone, nothing to do" and 400/ValidationException as "the request named something wrong" draws the opposite conclusion from AWS; cleanup and reconciliation logic that inspects the error class to decide whether the parent asset still exists mis-routes.
Fix: the missing-path branch of the DeleteAssetFile handler (services/service-com-amazonaws-devopsagent-devopsagent/src/ops/delete_asset_file.rs) — once the asset resolves, refuse an unheld path with ValidationException/400 and the "Path '<path>' not found ... for DELETE" message, keeping ResourceNotFoundException/404 for an unresolved asset id.
Traces: devops-agent.delete-asset-file-unknown-path-in-skill-rejected-files-kept.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout. Per cause, expected (recorded AWS) vs actual (emulator):

Cause 1 — devops-agent.create-asset-file-on-occupied-skill-path-rejected, CreateAssetFile on an occupied path:
  expected (code, message) = ('ValidationException', "File '<path>' already exists. Use UpdateAssetFile to replace its contents.")
  actual   = ('ConflictException', 'A file already exists at <path> in asset <assetId>')
  The check's second probe additionally expects the skill-entry variant ('ValidationException', "File '<path>' already exists on this skill. Use UpdateAssetFile to replace its contents."). Assertion text from the run: "re-creating a reference path gave ('ConflictException', 'A file already exists at references/notes.md in asset ki-a7ca2c50-ce79-442f-909c-37a046d4eebc')". The path 'references/notes.md' and that asset id are this run's values; the requirements are the error class and the message templates.

Cause 2 — devops-agent.create-asset-file-rejects-text-over-length-limit, CreateAssetFile with text of (max+1) characters:
  expected = ('ValidationException', "1 validation error detected. Value with length 6291457 at '/content/text' failed to satisfy constraint: Member must have length less than or equal to 6291456")
  actual   = ('ContentSizeExceededException', 'The content exceeds the maximum size of 6291456 bytes for one asset')
  6291456 is the modeled maximum (AssetFileBody.text @length max); 6291457 is the length the request carried.

Cause 3 — devops-agent.delete-asset-file-rejected-for-unknown-asset-in-live-space, GetAssetFile of a deleted path:
  expected = ('ResourceNotFoundException', 'Resource not found: <path>', 404)
  actual   = ('ResourceNotFoundException', 'Asset file not found: <path>', 404)
  Run text: "the deleted file should be unreadable: ('ResourceNotFoundException', 'Asset file not found: runbook.md', 404)". Only the message prefix diverges; 'runbook.md' is the request's path.

Cause 4 — devops-agent.delete-asset-file-unknown-path-in-skill-rejected-files-kept, DeleteAssetFile of a path the asset does not hold:
  expected = ('ValidationException', message starting "Path '<path>' not found" and ending " for DELETE", 400)
  actual   = ('ResourceNotFoundException', 'Asset file not found: <path>', 404)
  Run text: "delete of a path the skill does not hold: ('ResourceNotFoundException', 'Asset file not found: missing.md', 404)". The same divergence is asserted a second time in the check for a path removed by a prior successful delete ('thresholds.md'). The path names are this run's values.

## Steps to Reproduce
Boot the emulator from this checkout and replay the four named behavioral checks. By hand, against a live agent space (CreateAgentSpace) holding a skill asset created with content {"file": {"path": "SKILL.md", "body": {"text": "# main"}}}:
1. Cause 1: POST /asset/agent-space/{agentSpaceId}/assets/{assetId}/files/references/notes.md with content {"text": "first notes"} (succeeds), then POST the SAME path again — expect 400 ValidationException "File 'references/notes.md' already exists. Use UpdateAssetFile to replace its contents."; the emulator answers 409 ConflictException 'A file already exists at references/notes.md in asset <assetId>'. Repeat on 'SKILL.md' — expect the "... already exists on this skill. ..." variant.
2. Cause 2: POST .../files/references/oversize.md with content {"text": "b" * 6291457} — expect 400 ValidationException "1 validation error detected. Value with length 6291457 at '/content/text' failed to satisfy constraint: Member must have length less than or equal to 6291456"; the emulator answers 413 ContentSizeExceededException.
3. Cause 3: create .../files/runbook.md, DELETE it (succeeds), then GET .../files/runbook.md — expect 404 ResourceNotFoundException 'Resource not found: runbook.md'; the emulator answers 404 'Asset file not found: runbook.md'.
4. Cause 4: DELETE .../files/missing.md on an asset that holds only SKILL.md and thresholds.md — expect 400 ValidationException with a message starting "Path 'missing.md' not found" and ending " for DELETE"; the emulator answers 404 ResourceNotFoundException 'Asset file not found: missing.md'. Then DELETE .../files/thresholds.md (succeeds) and DELETE it again — same expected 400 ValidationException. Note the control in the same check: DELETE with an assetId the space does not hold correctly yields 404 ResourceNotFoundException 'Asset not found: <assetId>'.
