Issue-Source: trace-sweep-divergence
Issue-Trace: qconnect-create-content-after-knowledge-base-deleted
Issue-Step: task#3
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: qconnect-create-content-after-knowledge-base-deleted
Issue-Shape-Id: com.amazonaws.qconnect#WisdomService
Issue-Key: wisdom|GetKnowledgeBase|2xx->2xx|$.knowledgeBase.lastModifiedTime
Issue-Commit: dc7e8ca26ac19c39914d40aab92c008f76ab1610

# wisdom GetKnowledgeBase serializes lastModifiedTime with sub-millisecond precision instead of AWS epoch-seconds millisecond precision

> _Note: this issue was identified against the code base at commit `dc7e8ca26ac19c39914d40aab92c008f76ab1610`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetKnowledgeBase

## Description
Cause 1 of 1 - GetKnowledgeBase emits $.knowledgeBase.lastModifiedTime as an epoch value with microsecond fractional digits.
AWS: Smithy (com.amazonaws.qconnect) GetKnowledgeBase -> output knowledgeBase: KnowledgeBaseData; KnowledgeBaseData.lastModifiedTime -> Timestamp, documented as "The timestamp when the knowledge base was last modified" (the sibling lastContentModificationTime carries @timestampFormat epoch-seconds, and restJson1's default timestamp format for a JSON body member is epoch-seconds, so this member is serialized as an epoch-seconds number). Recorded behavior shows AWS rendering that number with at most millisecond resolution - three fractional digits (e.g. a value of the form <10-digit epoch>.<3 digits>) - and the value is the knowledge base's stored last-modification instant, stable across repeated reads of an unmodified knowledge base. The per-run absolute instant is of course environment-specific and is NOT the requirement here; the fractional precision and the value's provenance are.
Emulator: returns the same member with six fractional digits (microseconds), e.g. 1795970928.077656 against a recorded 1795276248.075.
Why: a client that round-trips or compares the field against AWS-shaped values gets a number of a precision AWS never emits; SDKs and consumers that parse epoch-seconds into millisecond-resolution timestamp types (or that re-serialize the value for ETag/If-Modified-Since-style comparison, cache keys, or change detection) see spurious sub-millisecond digits, and any assertion or fixture keyed on AWS's 3-digit rendering fails. It also leaks the emulator's internal clock resolution as part of the public wire shape.
Fix: the timestamp serializer used for KnowledgeBaseData in the GetKnowledgeBase (and sibling knowledge-base read/write) response path - epoch-seconds numbers must be truncated/rounded to millisecond resolution, and lastModifiedTime must be read from the stored knowledge-base record rather than recomputed at response time.
Related: the open issue 20261127T234914Z-wisdom-seven-wire-divergences-in-the-knowledge-base.md owns the CreateKnowledgeBase lastModifiedTime cluster (fixture qconnect-kb-search-delete-refusals#setup#1) and the absent lastModified fields; it does NOT carry this GetKnowledgeBase cluster's replay key, which is why this is filed separately.
Traces: qconnect-create-content-after-knowledge-base-deleted#task#3.

## Evidence
Fixture qconnect-create-content-after-knowledge-base-deleted, step task#3, operation GetKnowledgeBase, service wisdom. Status expected 200 / actual 200 (shape otherwise matched).
  divergence detail: $.knowledgeBase.lastModifiedTime: value_mismatch (expected 1795276248.075, got 1795970928.077656)
  -> recorded AWS rendering carries 3 fractional digits (millisecond resolution); the emulator renders 6 (microsecond resolution).
Model evidence: smithy_query shape=KnowledgeBaseData on services/service-com-amazonaws-qconnect-wisdomservice/smithy-model/com-amazonaws-qconnect-wisdomservice.json - lastModifiedTime -> Timestamp (restJson1 JSON-body default epoch-seconds; sibling lastContentModificationTime explicitly @timestampFormat epoch-seconds).

## Steps to Reproduce
1. Replay the wire corpus (replay_wire_corpus) against the emulator built from this checkout.
2. Fixture qconnect-create-content-after-knowledge-base-deleted, step task#3: GET /knowledgeBases/{knowledgeBaseId} after the knowledge base has been created and content written.
3. Inspect $.knowledgeBase.lastModifiedTime in the 200 response: it carries six fractional digits (microseconds). AWS emits an epoch-seconds number with at most three fractional digits.
4. Issue a second GetKnowledgeBase for the same unmodified knowledge base and confirm the value is the stored last-modification instant, not a freshly computed one.
5. Re-replay this fixture step after the fix; the field must be a millisecond-resolution epoch-seconds number sourced from stored state.
