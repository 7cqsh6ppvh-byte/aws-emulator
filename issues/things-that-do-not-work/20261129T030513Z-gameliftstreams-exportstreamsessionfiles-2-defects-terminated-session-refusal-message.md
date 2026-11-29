Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: gameliftstreams.export-stream-session-files-after-termination-rejected gameliftstreams.exported-session-files-land-in-own-bucket-as-zip
Issue-Shape-Id: com.amazonaws.gameliftstreams#GameLiftStreams
Issue-Key: gameliftstreams.export-stream-session-files-after-termination-rejected|run#39|AssertionError|assert (code, stated) == expected, (
Issue-Key: gameliftstreams.exported-session-files-land-in-own-bucket-as-zip|run#44|AssertionError|assert len(markers) == 1, f"no single application/ marker among {len(names)} entries: {names[:20]!r}"
Issue-Commit: 0fe04ee0963d1471235c742b1c66ed96c148a0f1

# gameliftstreams ExportStreamSessionFiles: 2 defects — TERMINATED-session refusal message is not AWS's wording, and the exported .zip carries only empty folder entries

> _Note: this issue was identified against the code base at commit `0fe04ee0963d1471235c742b1c66ed96c148a0f1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExportStreamSessionFiles

## Description
Two net-new root causes in the gameliftstreams file-export path. Both are reached only after a stream session is started and exported, so neither is covered by the open issues 20261127T103056Z-gameliftstreams-8-control-plane-fidelity-defects-6-character.md (control-plane ids/guards), 20261127T120935Z-gameliftstreams-validationexception-bodies-diverge-from-aws-raw-pattern.md (raw @pattern echo / collection-count rendering / query-parameter coercion in ValidationException bodies), or the three UNIMPLEMENTED ListStreamSessions / ListStreamSessionsByAccount / UpdateApplication stub issues.

Cause 1 of 2: ExportStreamSessionFiles on a session that is not in progress is refused with the wrong error MESSAGE.
  AWS: Smithy: ExportStreamSessionFiles, PUT /streamgroups/{Identifier}/streamsessions/{StreamSessionIdentifier}/exportfiles, errors include ValidationException (@httpError 400). Its documentation states "You can only call this action on a stream session that is in progress, specifically in one of the following statuses ACTIVE, CONNECTED, PENDING_CLIENT_RECONNECTION, and RECONNECTING." The recorded AWS refusal for a session outside that set is HTTP 400 / ValidationException with the message template: fixed text "GameLiftStreams cannot enable export stream session files for session " + <the stream session ARN from the request/state> + " because the status is " + <the session's current StreamSessionStatus from state> + ", but must be ACTIVE, CONNECTED, PENDING_CLIENT_RECONNECTION, or RECONNECTING. Wait for the session to activate before exporting files."; in the TERMINATED case the recording ends with the further fixed sentence "Terminated sessions cannot be exported." Every message of this service then carries the per-request fixed suffix " (Internal ID: <uuid>)", whose uuid is a per-request value and not part of the template.
  Emulator: same status 400 and same code ValidationException, but a different message: "Stream session '<session ARN>' is not in ACTIVE, CONNECTED, PENDING_CLIENT_RECONNECTION or RECONNECTING status for file export (Internal ID: <uuid>)". It never names the status the session actually holds, uses the service's own re-worded phrasing instead of AWS's, drops the Oxford comma before "or RECONNECTING", and omits both the "Wait for the session to activate before exporting files." and the "Terminated sessions cannot be exported." sentences.
  Why: a client that matches or surfaces AWS's message text (log scrapers, support runbooks, SDK-level retry/branching on message content, and users reading the operator-facing remediation sentence) gets neither the remediation guidance nor the session's actual status, so it cannot tell "not yet ACTIVE, retry" from "TERMINATED, never retry" — exactly the distinction AWS's message makes.
  Fix: the refusal builder for this operation's status gate — the `not_in_progress` helper in the ExportStreamSessionFiles handler — must render AWS's template and interpolate the stored session status, not a locally invented sentence. Note the handler's own doc comment says it deliberately re-words the refusal to match CreateStreamSessionAdminShell; AWS words the two operations' refusals differently, so that choice is the defect.
  Traces: gameliftstreams.export-stream-session-files-after-termination-rejected.

Cause 2 of 2: the exported .zip contains only the three empty folder entries and none of the files the application wrote.
  AWS: Smithy doc for ExportStreamSessionFiles: "Amazon GameLift Streams produces a compressed folder that contains all of the files and directories that were modified or created by the application during the stream session" and "Amazon GameLift Streams collects the following generated and modified files. Find them in the corresponding folders in the .zip archive. application/: The folder where your application or game is stored. profile/: The user profile folder. temp/: The system temp folder." So the archive object the export writes to the caller's S3 location holds the FILES created or modified by the application under those folders — a file the application wrote into its own folder appears as an entry under application/ with that application's bytes.
  Emulator: the export reports ExportFilesMetadata Status SUCCEEDED at the requested OutputUri, and the object is really written, but the archive's entry list is exactly ['application/', 'profile/', 'temp/'] — three directory entries and zero files. A file the application wrote during the session is absent, so reading the archive for it finds nothing.
  Why: a client using the export for its documented purpose — debugging or verifying what the application produced (logs, crash dumps, save files, user data, screenshots) — gets a SUCCEEDED export whose archive can never contain any of it. The success report is indistinguishable from a real one, so the failure is silent: the client concludes the application produced no output rather than that the emulator collected none.
  Fix: the export archive builder in the service's state layer (`archive_bytes` / the exported-files module reached by the ExportStreamSessionFiles handler) must populate the collected folders from the session's application content rather than emitting folder entries only; it currently documents emitting no file as intentional because no application process runs, which is what diverges.
  Traces: gameliftstreams.exported-session-files-land-in-own-bucket-as-zip.

## Evidence
Cause 1 — check gameliftstreams.export-stream-session-files-after-termination-rejected, after the session reached TERMINATED and a second ExportStreamSessionFiles was issued:
  expected (AWS): code 'ValidationException', message "GameLiftStreams cannot enable export stream session files for session <sessionArn> because the status is TERMINATED, but must be ACTIVE, CONNECTED, PENDING_CLIENT_RECONNECTION, or RECONNECTING. Wait for the session to activate before exporting files. Terminated sessions cannot be exported." (+ " (Internal ID: <uuid>)")
  actual (emulator): code 'ValidationException', message "Stream session '<sessionArn>' is not in ACTIVE, CONNECTED, PENDING_CLIENT_RECONNECTION or RECONNECTING status for file export (Internal ID: <uuid>)"
  AssertionError: export on a TERMINATED session: got 'ValidationException' "Stream session '...' is not in ACTIVE, CONNECTED, PENDING_CLIENT_RECONNECTION or RECONNECTING status for file export (Internal ID: ...)"
  (The ARN, status word and uuid above are the variable parts; the surrounding sentences are the fixed text.)

Cause 2 — check gameliftstreams.exported-session-files-land-in-own-bucket-as-zip: the application wrote a marker file during the session, the export was requested at s3://<bucket>/exports/<token>.zip, GetStreamSession reported ExportFilesMetadata Status=SUCCEEDED with that OutputUri, and the object exists; opening it as a zip gives
  AssertionError: no single application/ marker among 3 entries: ['application/', 'profile/', 'temp/']
  expected (AWS): exactly one entry under application/ holding the file the application wrote, whose bytes equal what the application wrote.
  actual (emulator): three directory entries, no file entries at all.

## Steps to Reproduce
Common setup (both causes): create an S3 bucket; CreateApplication from s3://<bucket>/app/ with RuntimeEnvironment UBUNTU 22_04_LTS and wait for READY; CreateStreamGroup StreamClass gen6n_small with a LocationConfiguration in the request region and wait for the group and that location to be ACTIVE; AssociateApplications; StartStreamSession with Protocol=WebRTC and a fully-gathered receive-only audio/video SDP offer; wait for the session to be ACTIVE.

Cause 1: call ExportStreamSessionFiles(Identifier=<groupArn>, StreamSessionIdentifier=<sessionArn>, OutputUri=s3://<bucket>/exports/first.zip); TerminateStreamSession and poll GetStreamSession until Status=TERMINATED and ExportFilesMetadata.Status=SUCCEEDED; then call ExportStreamSessionFiles again with OutputUri=s3://<bucket>/exports/late.zip. Observe HTTP 400 ValidationException whose message is the emulator's "... is not in ACTIVE, CONNECTED, PENDING_CLIENT_RECONNECTION or RECONNECTING status for file export" instead of AWS's "GameLiftStreams cannot enable export stream session files for session ... because the status is TERMINATED, but must be ... Wait for the session to activate before exporting files. Terminated sessions cannot be exported."

Cause 2: have the application write a marker file during the session; call ExportStreamSessionFiles(OutputUri=s3://<bucket>/exports/<token>.zip); TerminateStreamSession; poll GetStreamSession until ExportFilesMetadata.Status is SUCCEEDED or FAILED; GetObject the exported key and list the zip's entries. Observe exactly ['application/', 'profile/', 'temp/'] and no file entry for the marker the application wrote.
