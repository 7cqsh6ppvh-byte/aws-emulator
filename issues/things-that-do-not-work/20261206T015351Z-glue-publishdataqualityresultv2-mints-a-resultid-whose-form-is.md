Issue-Source: trace-sweep-divergence
Issue-Trace: glue-publish-data-quality-result-v2-input-rejections
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: glue-publish-data-quality-result-v2-input-rejections
Issue-Shape-Id: com.amazonaws.glue#AWSGlue
Issue-Key: glue|PublishDataQualityResultV2|2xx->2xx|$.ResultId
Issue-Commit: bab850f82df7fff410692c4eec7941c9dc9e950b

# glue PublishDataQualityResultV2 mints a ResultId whose form is not the service's

> _Note: this issue was identified against the code base at commit `bab850f82df7fff410692c4eec7941c9dc9e950b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PublishDataQualityResultV2

## Description
One net-new cause in the glue emulator's data-quality publish path. The call answers HTTP 200, so no client sees an error: the body simply carries a result identifier whose form is not the one the service mints.

Cause 1 of 1: PublishDataQualityResultV2 returns a ResultId that does not have the service's identifier form.
AWS: recorded behavior only. Smithy: PublishDataQualityResultV2 -> PublishDataQualityResultV2Response.ResultId, target HashString, @required, @length min 1 max 255, @pattern ^[\u0020-\uD7FF\uE000-\uFFFD\uD800\uDC00-\uDBFF\uDFFF\t]* (printable charset only), documented as "The ID of the result." The same HashString id is what GetDataQualityResult takes back as its @required input ResultId, so it is the client-visible handle for the published result. The model therefore constrains only length and charset and says nothing about the identifier's form, and the recording does not pin the id's exact bytes - they are minted per publish and are a per-run value. What the recording does pin is the id's FORM, and the emulator's id fails it. The requirement is that the response's ResultId is an opaque service-shaped result handle of the form the service mints, re-presentable to GetDataQualityResult; the literal characters of any one run are not part of the requirement.
Emulator: HTTP 200 whose $.ResultId is a fixed literal prefix 'dqresult-' concatenated with a 32-character lowercase hex digest (observed in this replay as 'dqresult-' followed by a 32-hex string), which fails the recorded id's form. In that value the only fixed text is the 'dqresult-' prefix and the hex-digest envelope around it; the digest characters themselves are a per-run value derived from the request and are not the divergence. Hypothesis: the handler derives the id by hashing the publish request and wrapping the digest in its own 'dqresult-' envelope, rather than minting an opaque identifier in the service's form.
Why: the ResultId is the only handle a client gets back from a publish, and it is the input to GetDataQualityResult and the key it correlates ListDataQualityResults/ListDataQualityResultsV2 entries by. A client that validates, parses, pattern-matches or length-checks the handle before persisting it - or that round-trips it through a store with charset/length assumptions taken from AWS - accepts it against AWS and rejects or mangles it against the emulator. Because the emulator's id is a digest of the request rather than an opaque per-publish handle, two publishes of identical content can also collide on one id where AWS hands back distinct handles, so a client keying its own records by ResultId silently overwrites one result with another.
Fix: the PublishDataQualityResultV2 handler's result-id minting (the operation's state/id-generation component) and its output serializer - mint the identifier in the service's form instead of wrapping a request digest in an emulator-authored 'dqresult-' envelope, and keep it the same handle GetDataQualityResult resolves.
Related open issue 20261205T041518Z-glue-read-and-list-responses-omit-modeled-members.md covers the same wrong-shaped-id family for other operations (its cause 6 is the GetTables NextToken form and its cause 8 is GetWorkflow's node/edge ids); it carries no Issue-Key or trace for PublishDataQualityResultV2 and does not own this fixture/step, so this cause is net-new and is not closed by fixing that one.
Traces: glue-publish-data-quality-result-v2-input-rejections#task#5.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: 232 fixtures, 1709 steps, 1582 passed, 126 mismatched, 25 divergence clusters, score 92.6%. emulator_up=true, bootstrap_signal=false.

PublishDataQualityResultV2, fixture glue-publish-data-quality-result-v2-input-rejections step task#5 (cluster affected_count=1, verdict=mismatch, stub_path empty, owned_by empty - the only unowned cluster in the whole corpus):
  expected status 200, actual status 200
  detail: "$.ResultId: value_mismatch (expected '<shaped-not-asserted>', got 'dqresult-fc886e20cf8e28afb390c69e1aa22d2b')"

Expected: HTTP 200 whose ResultId is a service-shaped, opaque data-quality result handle. The recorded id is reported as '<shaped-not-asserted>', i.e. the corpus asserts the id's form and deliberately does not assert its bytes, because the id is minted per publish. The replay verdict is value_mismatch against that form, so the emulator's id does not satisfy it.

Actual: HTTP 200 whose ResultId is the literal prefix 'dqresult-' followed by a 32-character lowercase hex digest. The digest shown above is this run's value and is NOT the requirement; the divergence is the 'dqresult-<32 hex>' envelope, which is fixed text the emulator authors on every publish.

Model evidence (services/service-com-amazonaws-glue-awsglue/smithy-model/com-amazonaws-glue-awsglue.json): PublishDataQualityResultV2Response.ResultId -> HashString, @required, @length 1..255, @pattern printable-charset only; GetDataQualityResultRequest.ResultId -> the same HashString, @required. No modeled pattern, prefix or format trait pins the id's form, which is why the AWS requirement here is recorded behavior only.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from that checkout.
2. Replay the simparity-wire-aws-v1 wire corpus against it (replay_wire_corpus).
3. Replay fixture glue-publish-data-quality-result-v2-input-rejections and run it through to step task#5 - the step that issues a valid PublishDataQualityResultV2 (required Dimensions, Score, RuleResults and EvaluationContext all present) after the fixture's earlier input-rejection steps.
4. Read the 200 response body's ResultId and compare its form - not its literal characters - with the recorded id's form: the emulator returns the fixed text 'dqresult-' followed by a 32-character lowercase hex digest.
5. Confirm the id is the emulator's own envelope rather than an opaque service-form handle: publish twice with identical content and observe that the digest-derived id repeats instead of a distinct handle being minted per publish, then feed the id back to GetDataQualityResult to confirm the emulator resolves only its own form.
