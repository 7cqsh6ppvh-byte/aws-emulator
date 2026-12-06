Issue-Source: trace-sweep-divergence
Issue-Trace: search-text-validation-rejected
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: search-text-validation-rejected
Issue-Shape-Id: com.amazonaws.geoplaces#PlacesService
Issue-Key: geo-places|SearchText|4xx->4xx|$.fieldList[name="BiasPosition"]
Issue-Key: geo-places|SearchText|4xx->4xx|$.fieldList[name="MaxResults"]
Issue-Commit: bab850f82df7fff410692c4eec7941c9dc9e950b

# SearchText ValidationException omits a FieldList entry per member set beside QueryId

> _Note: this issue was identified against the code base at commit `bab850f82df7fff410692c4eec7941c9dc9e950b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SearchText

## Description
Cause 1 of 1: SearchText refuses a request that names its query with QueryId while also setting members that may not accompany an id, but it reports only ONE of the offending members in the ValidationException FieldList and silently drops the rest.

AWS: Smithy models SearchText's only client-side refusal as ValidationException (HTTP 400), whose shape is Message (jsonName "message", @required), Reason (jsonName "reason", @required, ValidationExceptionReason) and FieldList (jsonName "fieldList", @required, list of ValidationExceptionField{Name/"name" @required, Message/"message" @required} - "The input fails to satisfy the constraints specified by the Amazon Location service"). SearchTextRequest$QueryId states "Exactly one of the following fields must be set: QueryText or QueryId"; the model says nothing further about which other members may ride along with an id, so for that the recorded behavior is the requirement. Recorded behavior: a SearchText request that sets QueryId together with MaxResults and with BiasPosition is answered HTTP 400 ValidationException carrying ONE FieldList entry per member that may not be set beside the id - name "MaxResults" with message "Only one of the following fields may be set: 'QueryId', 'MaxResults'." and name "BiasPosition" with message "Only one of the following fields may be set: 'QueryId', 'BiasPosition'." In that message the fixed text is "Only one of the following fields may be set: " followed by the single-quoted member names separated by ", " and a terminating "."; the variable parts are the member names themselves - "QueryId" and the member from the request that conflicts with it, each spelled exactly as SearchTextRequest declares it. Nothing in the message is a per-run value.

Emulator: the emulator answers the same request with HTTP 400 and a ValidationException whose FieldList contains NEITHER entry: replay reports `$.fieldList[name="MaxResults"]: missing (expected {'name': 'MaxResults', 'message': "Only one of the following fields may be set: 'QueryId', 'MaxResults'."}, got None)` and `$.fieldList[name="BiasPosition"]: missing (expected {'name': 'BiasPosition', 'message': "Only one of the following fields may be set: 'QueryId', 'BiasPosition'."}, got None)`. The status, reason and top-level message agree; only the per-member entries are absent. The handler's QueryId branch recognises exactly one member as conflicting with an id - QUERY_ID_CONFLICT = "QueryText" - and builds the FieldList from that single name, so every other member supplied beside the id is accepted without ever being named in the FieldList.

Why: a client reads ValidationException.FieldList to learn WHICH input members it must change, and SDK/console surfaces render that list field by field. Against AWS the caller is told both MaxResults and BiasPosition conflict with the QueryId it passed and can drop them; against the emulator the list omits them, so a caller that corrects only what the FieldList names re-sends a request that AWS still refuses - the emulator reports an incomplete cause for a refusal it otherwise agrees on, and a caller validating against it cannot discover the per-member rule at all.

Fix: SearchText's request validation (the QueryId branch of the handler) and the ValidationException it constructs - the set of members treated as conflicting with QueryId, and the FieldList assembly that must emit one ValidationExceptionField per conflicting member present on the request, each with the only-one-of message naming 'QueryId' and that member, in the order SearchTextRequest declares the members. Note that the open issue "SearchText refuses a QueryId request that carries the search area the model requires" (20261201T233738Z-geo-places-searchtext-wrong-behavior.md) argues the opposite direction for BiasPosition/MaxResults on the strength of the model's prose alone; it does not cover this divergence, and the recorded response shows AWS does report those two members as conflicting with QueryId.

Traces: fixture search-text-validation-rejected, step task#2 (SearchText, expected 400 / actual 400, FieldList entries for MaxResults and BiasPosition missing).

## Evidence
Replay cluster (service geo-places, operation SearchText, verdict mismatch, fixture search-text-validation-rejected, step task#2):
  expected_status 400, actual_status 400
  detail: $.fieldList[name="MaxResults"]: missing (expected {'name': 'MaxResults', 'message': "Only one of the following fields may be set: 'QueryId', 'MaxResults'."}, got None)
          $.fieldList[name="BiasPosition"]: missing (expected {'name': 'BiasPosition', 'message': "Only one of the following fields may be set: 'QueryId', 'BiasPosition'."}, got None)
  divergence_key: service=geo-places|SearchText|status=400->400|keys=$.fieldList[name="BiasPosition"],$.fieldList[name="MaxResults"]

Expected (AWS, recorded): HTTP 400 ValidationException with reason FieldValidationFailed and a fieldList entry per conflicting member, including
  {"name": "MaxResults", "message": "Only one of the following fields may be set: 'QueryId', 'MaxResults'."}
  {"name": "BiasPosition", "message": "Only one of the following fields may be set: 'QueryId', 'BiasPosition'."}
Actual (emulator): HTTP 400 ValidationException whose fieldList contains neither entry.

Smithy (services/service-com-amazonaws-geoplaces-placesservice/smithy-model/com-amazonaws-geoplaces-placesservice.json):
  SearchText errors: ValidationException (httpError 400), AccessDeniedException 403, ThrottlingException 429, InternalServerException 500; http POST /v2/search-text.
  ValidationException members: Message (jsonName "message", required), Reason (jsonName "reason", required), FieldList (jsonName "fieldList", required, list<ValidationExceptionField>).
  ValidationExceptionField members: Name ("name", required), Message ("message", required).
  SearchTextRequest$QueryId (len 1..500): "Exactly one of the following fields must be set: QueryText or QueryId."
  SearchTextRequest$MaxResults: Integer, range 1..100. SearchTextRequest$BiasPosition: Position, len 2..2.

Emulator source cited for location only:
  services/service-com-amazonaws-geoplaces-placesservice/src/ops/search_text.rs:168 - `const QUERY_ID_CONFLICT: &str = "QueryText";` (a single member)
  search_text.rs:178-195 - `query_id_exception` builds field_list from that one member
  search_text.rs:291-316 - the QueryId branch raises it only when QueryText is also set
  services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:2701-2706 - `only_one_of` renders "Only one of the following fields may be set: {quoted members}."

## Steps to Reproduce
1. Boot the emulator and replay fixture `search-text-validation-rejected`, step `task#2`.
2. Equivalently, by hand: POST /v2/search-text with a body that names the query by QueryId and also sets MaxResults and BiasPosition, e.g. {"QueryId": "<an id minted by POST /v2/suggest>", "QueryText": "<any text>", "MaxResults": 5, "BiasPosition": [<lng>, <lat>]}.
3. Observe HTTP 400 ValidationException. Expected (AWS): fieldList contains one entry per member that may not accompany the id, including {"name":"MaxResults","message":"Only one of the following fields may be set: 'QueryId', 'MaxResults'."} and {"name":"BiasPosition","message":"Only one of the following fields may be set: 'QueryId', 'BiasPosition'."}.
4. Actual: fieldList carries neither entry - only the single QueryText conflict is reported.
