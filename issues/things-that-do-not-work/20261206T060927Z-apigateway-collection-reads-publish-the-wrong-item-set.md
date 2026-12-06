Issue-Source: trace-sweep-divergence
Issue-Trace: apigateway-create-base-path-mapping-nonexistent-restapi-fails
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: apigateway-create-base-path-mapping-nonexistent-restapi-fails apigateway-documentation-parts-location-status-enum-rejected
Issue-Shape-Id: com.amazonaws.apigateway#BackplaneControlService
Issue-Key: apigateway|GetBasePathMappings|2xx->2xx|$
Issue-Key: apigateway|GetDocumentationParts|2xx->2xx|$.item[*]
Issue-Commit: 896c9a2655cd78b129d44a2c86b24cb202d2bc66

# apigateway collection reads publish the wrong item set: empty item array emitted and undocumented parts unlisted (2 causes)

> _Note: this issue was identified against the code base at commit `896c9a2655cd78b129d44a2c86b24cb202d2bc66`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetBasePathMappings

## Description
Two net-new causes, both in how the apigateway REST control plane projects a collection into its response envelope: one emits a collection member AWS omits, the other omits the members AWS lists. Related open issues do not carry these replay keys - 20261205T121841Z-apigateway-2-net-new-causes-getdocumentationparts-lists-content.md covers the DEFAULT documentation-part listing being polluted with content-less placeholders (behavioral corpus, no fixture step), and 20261203T033312Z-apigateway-2xx-bodies-still-publish-emulator-minted-addresses.md covers minted addresses and page tokens; neither covers an empty-list envelope or the undocumented-location listing below.

Cause 1 of 2: GetBasePathMappings serializes an empty collection as "item": [] where AWS omits the member entirely, so the 200 body is {} .
AWS: Smithy - GetBasePathMappings GET /domainnames/{domainName}/basepathmappings, output BasePathMappings{items (jsonName "item", ListOfBasePathMapping), position}; neither member is required nor has a default. Recorded behavior: a domain name with no base path mappings is answered HTTP 200 with the empty JSON object `{}` - the `item` key is absent, not an empty array.
Emulator: answers HTTP 200 with {"item": []}.
Why: the presence of the key is semantically load-bearing for clients that distinguish "member absent" from "member present and empty" - SDK response unions, JSON-diffing/golden-file tests, paginators that key off the first page's shape, and policy/provider code that reads `"item" in body`. A client written against AWS sees a body shape AWS never produces for this operation, which is also the opposite convention from the one this service uses elsewhere (the recorded GetApiKeys empty page DOES carry "item": []), so the per-operation serialization must follow the recording rather than one global rule.
Fix: the response serializer / output projection for GetBasePathMappings in the apigateway service - omit the `items` (jsonName "item") member when the mapping collection is empty rather than emitting an empty array.
Traces: apigateway-create-base-path-mapping-nonexistent-restapi-fails#task#4 (expected {}, got {"item": []}).

Cause 2 of 2: a GetDocumentationParts read that AWS answers with the API's undocumented entity locations comes back with an empty collection.
AWS: Smithy - GetDocumentationParts GET /restapis/{restApiId}/documentation/parts, output DocumentationParts{items (jsonName "item", ListOfDocumentationPart), position}; the input has a `locationStatus` member of enum LocationStatusType, documented as DOCUMENTED for DocumentationPart resources with content and UNDOCUMENTED for DocumentationPart resources without content. Recorded behavior for this step: HTTP 200 whose `item` list holds three entries, one per undocumented entity location of a freshly created REST API - the API itself (location {type: API}) and each default model (location {type: MODEL, name: Empty} and {type: MODEL, name: Error}). The member names/types in those locations are state values derived from the API's entities; the requirement is that every documentable entity with no content is listed.
Emulator: answers HTTP 200 with an empty `item` list - index 0, 1 and 2 are all absent - so no undocumented location is reported at all. Hypothesis: the undocumented-location projection is not implemented and the handler only ever enumerates stored parts; this is the mirror image of the already-filed default-listing defect, where the same placeholder entries are emitted in the listing AWS answers with content-bearing parts only.
Why: the documented workflow for authoring API documentation is to list the undocumented locations and then create a part for each one. A client that does this (the console flow, doc-generation tooling, template authoring) concludes the API has nothing left to document and silently produces no documentation; a client that diffs documented vs undocumented coverage computes 0 of 0.
Fix: the GetDocumentationParts handler and its listing projection in the apigateway service - enumerate the API's documentable entity locations (the API, its models, resources and methods) that have no stored part and return them for the undocumented listing, while keeping them out of the content-bearing listing.
Traces: apigateway-documentation-parts-location-status-enum-rejected#task#5 (expected three items at locations {type: API}, {type: MODEL, name: Empty}, {type: MODEL, name: Error}; got none).

## Evidence
Cause 1 - fixture apigateway-create-base-path-mapping-nonexistent-restapi-fails, step task#4, GetBasePathMappings: status 200 both sides; body mismatch at $ - expected {} , got {"item": []}.

Cause 2 - fixture apigateway-documentation-parts-location-status-enum-rejected, step task#5, GetDocumentationParts: status 200 both sides; $.item[0] missing (expected {"location": {"type": "API"}}), $.item[1] missing (expected {"location": {"name": "Empty", "type": "MODEL"}}), $.item[2] missing (expected {"location": {"name": "Error", "type": "MODEL"}}) - the emulator's item list is empty.

## Steps to Reproduce
Cause 1:
1. CreateDomainName(<a domain>) (or use any domain with no base path mappings).
2. GetBasePathMappings(domainName=<that domain>).
3. Expect 200 with body {} (no `item` key); observe 200 with {"item": []}.

Cause 2:
4. CreateRestApi(name=<any>) - this also creates the default models Empty and Error.
5. GetDocumentationParts(restApiId=<api>, locationStatus="UNDOCUMENTED") - the undocumented-location listing exercised by this fixture step.
6. Expect 200 listing one item per undocumented entity location: {type: API}, {type: MODEL, name: Empty}, {type: MODEL, name: Error}; observe 200 with an empty `item` list.
