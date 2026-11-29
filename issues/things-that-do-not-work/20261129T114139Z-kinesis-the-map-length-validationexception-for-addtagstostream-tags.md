Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kinesis.add-tags-to-stream-tag-count-beyond-stream-limit-rejected
Issue-Shape-Id: com.amazonaws.kinesis#Kinesis_20131202
Issue-Key: kinesis.add-tags-to-stream-tag-count-beyond-stream-limit-rejected|run#16|AssertionError|assert got == want, f"a 201-entry Tags map: expected {want!r}, got {got!r}"
Issue-Commit: 675b59692446da2e6263c7d04dbaba6986509e4a

# kinesis: the map-length ValidationException for AddTagsToStream.Tags omits the rendered map value when the map is non-empty

> _Note: this issue was identified against the code base at commit `675b59692446da2e6263c7d04dbaba6986509e4a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddTagsToStream

## Description
One net-new root cause, in Kinesis' shared constraint-violation renderer (map branch).

=== Cause 1 of 1: a non-empty map that breaks TagMap's @length max is refused with the rendered value dropped from the message ===

AWS: Smithy: AddTagsToStream.Tags targets com.amazonaws.kinesis#TagMap (map, @length min 1 max 200; key TagKey @length 1-128, value TagValue @length 0-256); AddTagsToStream binds ValidationException (client error, HTTP 400). For a violation of the MAP's own length bound AWS reports the violation on the map member and echoes the submitted map, rendered Java-map style, between "Value '" and "' at 'tags'": HTTP 400 ValidationException with message

  "<n> validation error(s) detected: Value '{<k1>=<v1>, <k2>=<v2>, ...}' at 'tags' failed to satisfy constraint: Member must have length less than or equal to <max>"

The FIXED text is "1 validation error detected: Value '", "' at 'tags' failed to satisfy constraint: Member must have length less than or equal to "; the VARIABLE parts are the rendered map (every submitted entry as "<key>=<value>", joined by ", ", in the map's key order, wrapped in braces) and the declared bound from the model (200). The emulator already serves exactly this form for the lower bound — the same check's empty-map probe, which expects "Value '{}' at 'tags' failed to satisfy constraint: Member must have length greater than or equal to 1", passes — so the defect is confined to maps that HAVE entries.

Emulator: same status (400) and same error code (ValidationException), but the quoted value is omitted entirely, leaving the value-free form: "1 validation error detected: Value at 'tags' failed to satisfy constraint: Member must have length less than or equal to 200". The renderer evidently only materialises a map value when the map is empty and falls back to the value-free sentence as soon as the map carries entries.

Why: for this error class the message is the contract. A client, CLI user, SDK retry/classification wrapper or log scraper that matches AWS' sentence never matches, and anything that extracts the rejected map from the diagnostic (the only machine-readable statement of what the service saw) finds no value where AWS always renders one. It also makes the two bounds of the same member report inconsistently: the min-length violation echoes '{}' while the max-length violation echoes nothing.

Fix: the map branch of the shared constraint-violation renderer behind the awsJson1_1 request validator — render the submitted map in the Java-map form for map-length violations regardless of entry count, the same way the empty-map case is already rendered. The same renderer backs every TagMap-bearing operation (AddTagsToStream, CreateStream, TagResource, CreateChannel), so the fix should hold for all of them.

Related but NOT covering this: open issue 20261128T011804Z-kinesis-10-net-new-causes-in-request-validation.md, cause 3, reports the map branch reporting per-entry paths ('tags.note') and dropping the '{}' token for the empty map. That issue's replay key for this check is the empty-map assertion (run#12, "an empty Tags map"), which now passes; the check has advanced to the 201-entry assertion and is not marked OWNED in the replay report, so the non-empty-map rendering is unclosed and is filed here.

Traces: kinesis.add-tags-to-stream-tag-count-beyond-stream-limit-rejected.

## Evidence
Cause 1 — check kinesis.add-tags-to-stream-tag-count-beyond-stream-limit-rejected, assertion at check line 113 ("a 201-entry Tags map"):

Request: AddTagsToStream(StreamName=<a PROVISIONED 1-shard stream>, Tags=<201 two-letter keys 'aA'..'hS', each value "v">), sent with botocore parameter validation disabled so the service grades it.

Expected (AWS): ('ValidationException', "1 validation error detected: Value '{aA=v, aB=v, aC=v, ... , hS=v}' at 'tags' failed to satisfy constraint: Member must have length less than or equal to 200") — i.e. all 201 submitted entries rendered "<key>=<value>", joined by ", ", inside braces. (The key names and the value "v" above are this check's inputs filling the template, not part of the required text.)

Actual (emulator): ('ValidationException', "1 validation error detected: Value at 'tags' failed to satisfy constraint: Member must have length less than or equal to 200") — the "'{...}' " segment between "Value " and "at 'tags'" is missing.

Status (400) and error code (ValidationException) agree; only the message diverges. The preceding probe in the same check — Tags={} expecting "... Value '{}' at 'tags' failed to satisfy constraint: Member must have length greater than or equal to 1" — PASSED, which localises the defect to the non-empty-map path.

## Steps to Reproduce
1. kinesis.create_stream(StreamName=S, ShardCount=1, StreamModeDetails={"StreamMode": "PROVISIONED"}) and wait for ACTIVE.
2. Build a client with botocore Config(parameter_validation=False) so the request reaches the service.
3. Call kinesis.add_tags_to_stream(StreamName=S, Tags={k: "v" for k in <201 distinct keys>}).
4. Read Error.Code and Error.Message: expect ValidationException whose message carries the whole submitted map rendered as "Value '{k1=v, k2=v, ...}' at 'tags' failed to satisfy constraint: Member must have length less than or equal to 200"; observe the same sentence with no rendered value ("Value at 'tags' ...").
5. For contrast, call the same operation with Tags={} — the message correctly renders "Value '{}' at 'tags' ...", showing only the non-empty path drops the value.
6. Re-replay kinesis.add-tags-to-stream-tag-count-beyond-stream-limit-rejected to confirm the fix (it also asserts the downstream 50-tag InvalidArgumentException behaviour, which must keep passing).
