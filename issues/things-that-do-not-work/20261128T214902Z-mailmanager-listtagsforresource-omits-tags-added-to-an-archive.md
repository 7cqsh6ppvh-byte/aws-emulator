Issue-Source: trace-sweep-divergence
Issue-Trace: mailmanager-archive-rename-retention-and-tags
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: mailmanager-archive-rename-retention-and-tags
Issue-Shape-Id: com.amazonaws.mailmanager#MailManagerSvc
Issue-Key: mailmanager|ListTagsForResource|2xx->2xx|$.Tags[Key="stage"]
Issue-Commit: ff716f035f37b67a4f8d7e3620dcc8d75fed41f8

# mailmanager ListTagsForResource omits tags added to an archive after creation

> _Note: this issue was identified against the code base at commit `ff716f035f37b67a4f8d7e3620dcc8d75fed41f8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListTagsForResource

## Description
Replay of the simparity-wire-aws-v1 corpus against the mailmanager emulator found ONE net-new defect in the archive tagging path. It is reported separately from the four response-construction causes already bundled in the open issue 20261127T193433Z-mailmanager-archive-and-address-list-responses-diverge-from.md (archive ARN resource-type token, UpdateArchive non-ACTIVE refusal, StopArchiveExport Message, CreateAddressListImportJob PreSignedUrl) because none of those causes covers tag state; that issue does not cover this one.

Cause 1 of 1: a tag applied to an existing MailManager archive is not reflected by ListTagsForResource - the tag is silently lost even though the tagging call reported success.
AWS: Smithy: ListTagsForResource takes ResourceArn (TaggableResourceArn, required, @pattern ^arn:aws(|-cn|-us-gov|-eusc):ses:[a-z0-9-]{1,20}:[0-9]{12}:(mailmanager-|addon-).+$) and returns Tags (TagList, REQUIRED, length 0..200) of com.amazonaws.mailmanager#Tag {Key: TagKey required, Value: TagValue required}; TagResource takes the same ResourceArn plus Tags (TagList, required), is @idempotent, returns an empty body, and models ConflictException(409)/ResourceNotFoundException(404)/ServiceQuotaExceededException(402)/ValidationException(400); CreateArchive also accepts an optional Tags member. The model does not spell out the read-after-write rule, so: recorded behavior only - the recording shows that after an archive is created and a tag is subsequently applied to it, ListTagsForResource on that archive's ARN returns the COMPLETE tag set: every tag supplied at CreateArchive plus every tag added afterwards by TagResource, each as a {Key, Value} pair with the key and value exactly as supplied in the request. The number of tags, and the key/value strings themselves, are request values, not part of the requirement; the requirement is that a tag the service accepted is present in the subsequent listing with the value it was set to.
Emulator: answers ListTagsForResource with HTTP 200 and a Tags list that is MISSING the entry for the tag that was added after creation - the replay reports $.Tags[Key="stage"]: missing (expected the Tag structure {Key: "stage", Value: "blue"}, got None), while the archive's other tags are returned. The preceding tagging call itself did not fail, so the write was acknowledged and then dropped. ("stage"/"blue" are this recording's request values filling the Tag template, not requirements.)
Why: a client relying on AWS's behavior treats a successful TagResource as durable: it tags a resource and then reads the tags back to confirm, or discovers resources by tag. Against this emulator the confirmation read comes back without the tag, so the client concludes the tag was never applied and either retries forever, reports the resource as untagged, or - for cost-allocation/ownership/environment tags such as a stage marker - routes the resource into the wrong bucket. Because the Tags member is required and present, there is no error for the client to branch on: the loss is silent. Tag-based IAM/ABAC conditions and infrastructure-as-code drift detection (which diffs desired tags against the listing) also diverge permanently rather than converging.
Fix: the mailmanager tag state plus the TagResource/ListTagsForResource handlers - tags must be stored against the archive resource keyed by its ARN and MERGED with (not replaced by, nor limited to) the tags captured at CreateArchive, so a post-creation TagResource write is visible to the next ListTagsForResource read; if the archive's stored tag map is keyed by an ARN the two handlers format differently, the read never sees the write. Note that the archive ARN formatter is itself diverging (Cause 1 of the open issue above), which is one plausible route to the two paths disagreeing - Hypothesis: a tag written under one ARN spelling and read under another.
Traces: mailmanager-archive-rename-retention-and-tags#task#6.

## Evidence
Replay summary: trace_set_id=simparity-wire-aws-v1, emulator_up=true, bootstrap_signal=false, steps_total=56, passed=42, mismatched=14, diverged=5, divergence_count=4, score_pct=75.0.

Cause 1 - ListTagsForResource, fixture mailmanager-archive-rename-retention-and-tags step task#6; status 200 expected, 200 actual (the divergence is in the body):
  divergence_key: service=mailmanager|ListTagsForResource|status=200->200|keys=$.Tags[Key="stage"]
  expected $.Tags[Key="stage"] = {"__type": "com.amazon.pancetta#Tag", "Key": "stage", "Value": "blue"}
  actual   $.Tags[Key="stage"] = None (no element with that Key in the returned Tags list)
  verdict: mismatch; stub_path: empty (not blocked by an unimplemented operation); owned_by: empty (no open issue carries this replay key).
  The key "stage" and value "blue" are the fixture request's values filling the Tag {Key, Value} template; the requirement is that the tag accepted for the archive appears in the listing with the value it was set to, not these literals.

Model citations: ListTagsForResource.ResourceArn -> TaggableResourceArn (required, length 20..1011, pattern ^arn:aws(|-cn|-us-gov|-eusc):ses:[a-z0-9-]{1,20}:[0-9]{12}:(mailmanager-|addon-).+$); ListTagsForResource.Tags -> TagList (REQUIRED, length 0..200), errors ResourceNotFoundException(404)/ValidationException(400), @readonly; TagResource.Tags -> TagList (required), @idempotent, empty output; CreateArchive.Tags -> TagList (optional); com.amazonaws.mailmanager#Tag = {Key: TagKey (required, 1..128), Value: TagValue (required, 0..256)}.

## Steps to Reproduce
Boot the emulator from this checkout and replay the simparity-wire-aws-v1 wire corpus (replay_wire_corpus) - the divergence is fixture mailmanager-archive-rename-retention-and-tags, step task#6.

Or exercise it directly against the mailmanager endpoint:
1. CreateArchive with an ArchiveName (optionally with a Tags list) and note the returned ArchiveId.
2. Build the archive's taggable ARN (arn:aws:ses:<region>:<account-id>:mailmanager-archive/<ArchiveId>) and call TagResource on it with a tag the archive did not already carry, e.g. Tags=[{Key: "stage", Value: "blue"}]. The call succeeds with an empty body.
3. Call ListTagsForResource with the same ResourceArn.
Expect: HTTP 200 whose Tags list contains EVERY tag the archive carries - the tags supplied at CreateArchive AND the tag added in step 2, with Key/Value exactly as supplied.
Actual: HTTP 200 whose Tags list omits the tag added in step 2 ($.Tags[Key="stage"] absent), so the acknowledged write is invisible to the read.
