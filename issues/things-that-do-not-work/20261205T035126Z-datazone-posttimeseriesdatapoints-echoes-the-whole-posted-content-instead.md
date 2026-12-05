Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: datazone.time-series-data-points-window-and-summary
Issue-Shape-Id: com.amazonaws.datazone#DataZone
Issue-Key: datazone.time-series-data-points-window-and-summary|run#11|AssertionError|assert echoed == {"passingPercentage": percent, "evaluationsCount": 1}, (
Issue-Commit: b554f59253d2c42ff352f23cdb775e30a031ab06

# datazone: PostTimeSeriesDataPoints echoes the whole posted content instead of only the form type's timeSeriesSummary members

> _Note: this issue was identified against the code base at commit `b554f59253d2c42ff352f23cdb775e30a031ab06`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PostTimeSeriesDataPoints

## Description
One net-new root cause in the datazone emulator, grounded in a failing behavioral check of this replay.

Cause 1 of 1: PostTimeSeriesDataPoints serves the full posted `content` document back in each `forms[].content`, instead of the summary projection AWS answers with — only the members the posted form type marks with the `@amazon.datazone#timeSeriesSummary` trait.

AWS: Smithy PostTimeSeriesDataPoints — POST /v2/domains/{domainIdentifier}/entities/{entityType}/{entityIdentifier}/time-series-data-points, success 201, @idempotent; input `forms` (TimeSeriesDataPointFormInputList) @required, output `forms` (TimeSeriesDataPointFormOutputList) whose member shape TimeSeriesDataPointFormOutput carries `id`, `formName`, `typeIdentifier`, `typeRevision`, `timestamp` and `content`. The model documents `content` only as "The content of the time series data points form" and says nothing about projection, so the rule is recorded behavior only: on a post, AWS answers each form's `content` as a JSON document holding JUST the summary members declared on the form type that `typeIdentifier` names — the members its Smithy model annotates `@amazon.datazone#timeSeriesSummary` (for the managed `amazon.datazone.DataQualityResultFormType` these are `passingPercentage` and `evaluationsCount`, as GetFormType's `model.smithy` for that type shows). The non-summary members of the document (here `evaluations`) are stored but NOT echoed on the post; they are served in full only by GetTimeSeriesDataPoint's `form.content`, while ListTimeSeriesDataPoints serves the same summary projection in each item's `contentSummary`. So the same posted document is rendered three ways: summary on post, summary in `contentSummary` on list, complete on get. The echoed `timestamp` and the minted `id` are unaffected (the id value itself is per-run and not a requirement). This is a success-path shape divergence: HTTP 201 with no error code involved.

Emulator: the handler builds every output form from the stored point verbatim (`stored.form_output()`), so `content` is the request's document byte-for-byte. Replay: `post answered content {'evaluations': [{'types': ['Completeness'], 'description': 'Completeness "order_id" >= 0.9', 'details': {}, 'applicableFields': ['order_id'], 'status': 'PASS'}], 'passingPercentage': 100.0, 'evaluationsCount': 1}, expected only the summary members` — i.e. the whole document where `{"passingPercentage": <posted value>, "evaluationsCount": <posted value>}` was due. The emulator has no notion of a summary projection anywhere on the time-series path, so the same defect is expected in ListTimeSeriesDataPoints' `contentSummary`; the check aborted on the post before reaching the list and get assertions, so those two remain unverified and the fix must cover them together with the post.

Why: a client relying on AWS reads the post response as the point's summary. Getting the complete document back makes the post response indistinguishable from a get, so (a) code that parses the post's `content` as the summary object finds unexpected members and either fails strict decoding or mis-reads the summary; (b) a client that trusts the post response as "what AWS persisted and summarizes" cannot tell which members the form type actually declares as summary, which is exactly the signal DataZone's data-quality surface is built on; and (c) payload size and content differ from AWS for every posted point, so size/ﬞprivacy assumptions about the post response (non-summary members are deliberately withheld) do not hold.

Fix: the response projection for the time-series form output — the summary rendering shared by PostTimeSeriesDataPoints' output builder, ListTimeSeriesDataPoints' `contentSummary` and (unprojected) GetTimeSeriesDataPoint's `form.content` — in the datazone state layer's time-series form-output construction, driven by the `@amazon.datazone#timeSeriesSummary` members of the resolved form type. It requires the summary-member list of the service-managed `amazon.datazone.*` form types to be reachable from the stored form type the post resolves (today that namespace is admitted with no stored form type behind it; see open issue 20261201T130411Z-datazone-cancelmetadatagenerationrun-not-found-message-is-invented-and.md, whose Cause 2 needs the same form-type schema for content validation — it reports accepting an UNDECLARED member on post and does NOT cover this projection defect).

Traces: datazone.time-series-data-points-window-and-summary.

## Evidence
Check datazone.time-series-data-points-window-and-summary [mismatch], after CreateRole/CreateDomain/GetDomain(AVAILABLE)/CreateProject/CreateAssetType/CreateAsset succeeded and GetFormType(formTypeIdentifier="amazon.datazone.DataQualityResultFormType") reported summary members {passingPercentage, evaluationsCount}:

Request: POST /v2/domains/<dzd-...>/entities/ASSET/<assetId>/time-series-data-points with forms=[{formName: <unique>, typeIdentifier: "amazon.datazone.DataQualityResultFormType", timestamp: <t>, content: {"evaluations": [{"types": ["Completeness"], "description": "Completeness \"order_id\" >= 0.9", "details": {}, "applicableFields": ["order_id"], "status": "PASS"}], "passingPercentage": 100.0, "evaluationsCount": 1}}] (botocore: dz.post_time_series_data_points(...)).

Expected (AWS): HTTP 201, forms[0].content parses to only the form type's timeSeriesSummary members — {"passingPercentage": <the posted percentage>, "evaluationsCount": <the posted count>} — with forms[0].timestamp echoing the posted timestamp and forms[0].id a minted data point id.

Actual (emulator): HTTP 201, forms[0].content parses to the ENTIRE posted document, including the non-summary member `evaluations`. Replay assertion: "AssertionError: post answered content {'evaluations': [{'types': ['Completeness'], 'description': 'Completeness \"order_id\" >= 0.9', 'details': {}, 'applicableFields': ['order_id'], 'status': 'PASS'}], 'passingPercentage': 100.0, 'evaluationsCount': 1}, expected only the summary members" (check_datazone_time_series_data_points_window_and_summary.py line 55). The concrete evaluation text/percentages above are this recording's values filling the template, not requirements.

Code under suspicion: services/service-com-amazonaws-datazone-datazone/src/ops/post_time_series_data_points.rs lines 369-388 build each output form from `stored.form_output()` with no projection; the same `form_output()` / summary rendering in the datazone time-series state module feeds ListTimeSeriesDataPoints' `contentSummary` and GetTimeSeriesDataPoint's `form.content`.

Unverified downstream of the abort (same cause, must be fixed together): ListTimeSeriesDataPoints items' `contentSummary` must also be the summary-only projection, the startedAt/endedAt window must exclude points on either side of it, and GetTimeSeriesDataPoint's `form.content` must be the COMPLETE posted document.

## Steps to Reproduce
1. CreateRole with a trust policy allowing datazone.amazonaws.com to sts:AssumeRole; CreateDomain(name=<unique>, domainExecutionRole=<that role ARN>); poll GetDomain until status AVAILABLE; CreateProject(domainIdentifier=<domain>, name=<unique>).
2. CreateAssetType(domainIdentifier=<domain>, owningProjectIdentifier=<project>, name=<unique>, formsInput={}) and CreateAsset of that type to obtain <assetId>.
3. GetFormType(domainIdentifier=<domain>, formTypeIdentifier="amazon.datazone.DataQualityResultFormType") and note which members its model.smithy annotates @amazon.datazone#timeSeriesSummary — passingPercentage and evaluationsCount.
4. PostTimeSeriesDataPoints(domainIdentifier=<domain>, entityIdentifier=<assetId>, entityType="ASSET", forms=[{formName: <unique>, typeIdentifier: "amazon.datazone.DataQualityResultFormType", timestamp: <any timestamp>, content: a one-rule data-quality document with members evaluations, passingPercentage and evaluationsCount}]).
5. Parse forms[0].content of the response. AWS returns only the summary members, {"passingPercentage": <posted>, "evaluationsCount": <posted>}; the emulator returns the whole posted document including `evaluations`.
6. Repeat the post at two further timestamps, then ListTimeSeriesDataPoints(..., formName=<unique>) and check each item's contentSummary is the same summary-only projection, and that a startedAt/endedAt window strictly inside the posted timestamps lists only the point inside it.
7. GetTimeSeriesDataPoint(..., formName=<unique>, identifier=<one posted id>) and check form.content is the COMPLETE posted document (evaluations included) and form.timestamp the posted timestamp.
