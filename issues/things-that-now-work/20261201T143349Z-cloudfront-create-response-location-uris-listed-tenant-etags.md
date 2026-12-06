Issue-Source: trace-sweep-divergence
Issue-Trace: cfdeep-invalidation-pagination-walk
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cfdeep-invalidation-pagination-walk cloudfront-distribution-create-invalidate-monitor-webacl cloudfront-icc-caller-reference-retry-and-conflict cloudfront-icc-distribution-identifier-mistakes cloudfront-icc-path-format-mistakes cloudfront-icc-per-object-batch-too-large cloudfront-icc-readback-identifier-and-paging-mistakes cloudfront-icc-reference-invalidation-settles-completed cloudfront-icc-sdk-batch-construction-mistakes cloudfront-invalidation-create-get-list cloudfront-invalidation-lifecycle cloudfront-connection-function-publish-lifecycle cloudfront-distribution-tenant-create-and-invalidate cloudfront-distribution-tenant-lifecycle cloudfront-get-public-key-wrong-resource-type-id-rejected cloudfront-public-key-and-key-group-lifecycle
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront|CreateInvalidation|2xx->2xx|$headers.location
Issue-Key: cloudfront|CreateConnectionFunction|2xx->2xx|$headers.location
Issue-Key: cloudfront|CreateInvalidationForDistributionTenant|2xx->2xx|$headers.location
Issue-Key: cloudfront|ListDistributionTenants|2xx->2xx|$.ListDistributionTenantsResult.DistributionTenantList.DistributionTenantSummary.ETag
Issue-Key: cloudfront|GetPublicKey|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Commit: 61907eab4af0e1af0f5d4e00306861f8752da170

# CloudFront create-response Location URIs, listed tenant ETags and the public-key refusal sentence are not derived from the resource

> _Note: this issue was identified against the code base at commit `61907eab4af0e1af0f5d4e00306861f8752da170`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateInvalidation

## Description
FIVE net-new causes, one service (cloudfront), one shared fault: the response metadata by which a client ADDRESSES, VERSIONS or DIAGNOSES a CloudFront resource is not derived from that resource. Causes 1-3 are the Location header of three create routes, whose authority is the socket the request arrived on and whose trailing new-resource identifier does not identify the resource the call just created (the replay verdict for all three is literally resource_not_identified). Cause 4 is the ETag a distribution tenant is listed with, which is not the tenant's current version. Cause 5 is the refusal sentence the public-key read route selects. In every case the emulator emits a value of its own manufacture where AWS emits one computed from the resource (or from the request's id form).

Related open issues that do NOT carry these replay keys (the replay reports all five clusters with stub_path empty and owned_by empty): 20261114T142904Z-cloudfront-reopens-generated-identifiers-and-published-domain-names.md records the same Location-authority fault on CreateResponseHeadersPolicy ONLY (and the DomainName forms) and names none of the three routes below; 20261201T064113Z-cloudfront-selects-the-id-format-refusal-and-the.md records the id-format/not-found inversion on GetAnycastIpList and the four field-level-encryption routes, in the OPPOSITE direction, and does not name GetPublicKey; 20261118T213617Z-cloudfront-public-key-lifecycle-refuses-creates-and-deletes.md covers CreatePublicKey/DeletePublicKey status divergences, not GetPublicKey's wording; 20261105T231732Z-cloudfront-readback-omits-defaulted-members-and-reports-stale.md covers stale Status/InProgressInvalidationBatches readback, not the tenant ETag. None of them owns a cause below.

Cause 1 of 5: CreateInvalidation's Location header does not identify the invalidation it created.
AWS:      201 with 'Location: <CloudFront service endpoint>/2020-05-31/distribution/<DistributionId>/invalidation/<Invalidation.Id>'. Smithy (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json): CreateInvalidation - POST /2020-05-31/distribution/{DistributionId}/invalidation, success code 201; output member Location bound to the 'Location' httpHeader, output member Invalidation is the httpPayload; Invalidation.Id is @required, 'The identifier for the invalidation request. For example: IDFDVBD632BHDS5'. Two properties of that URI are the requirement: (a) the authority is a service endpoint a client can resolve and address the new resource on - the recording shows AWS's own 'cloudfront.amazonaws.com'; (b) the final path segment is THE created invalidation's own Id, i.e. the same value the response body carries in Invalidation.Id and the value GetInvalidation accepts. The recorded literal URI is not the requirement; the shape and the provenance are.
Emulator: the authority is a bare IP literal with a port ('https://127.0.0.1:38791/...') and the trailing identifier is one the replay cannot bind to the created invalidation, so the step is reported with verdict code resource_not_identified on $headers.location. The distribution-id segment DOES match (E7IYCGPKTANSF3 on both sides), which isolates the failure to the authority and to the invalidation-id segment rather than to the whole template. The port in the URI is not even the port the emulator answers on (the replay summary reports the data listener on :33159).
Why:      Location is the documented way to address a just-created invalidation: a client that follows it (or that stores it to poll the invalidation to Completed) builds an address AWS would never have returned, and because the trailing id is not the created invalidation's id, following it addresses no invalidation at all - create-then-poll loops never observe their own invalidation finish. Hypothesis: the id segment is minted independently of the id written into the response body rather than read back from the stored resource.
Fix:      CreateInvalidation's response construction in the cloudfront invalidation component - derive the Location authority from the service endpoint rather than from the inbound request's host:port, and build the final segment from the stored invalidation's own Id (the same value serialized into Invalidation.Id).
Traces:   cfdeep-invalidation-pagination-walk#task#2 - the largest cluster in this replay, 12 affected steps across 12 fixtures (cfdeep-invalidation-pagination-walk#task#3, cloudfront-distribution-create-invalidate-monitor-webacl#task#3, cloudfront-icc-caller-reference-retry-and-conflict#task#2, cloudfront-icc-distribution-identifier-mistakes#task#5, cloudfront-icc-path-format-mistakes#task#5, cloudfront-icc-per-object-batch-too-large#task#3, cloudfront-icc-readback-identifier-and-paging-mistakes#task#2, cloudfront-icc-reference-invalidation-settles-completed#task#2, cloudfront-icc-sdk-batch-construction-mistakes#task#6, cloudfront-invalidation-create-get-list#task#2, cloudfront-invalidation-lifecycle#task#2), which shows the fault is on the route, not in one fixture's data.

Cause 2 of 5: CreateConnectionFunction's Location header has the same two defects.
AWS:      201 with 'Location: <CloudFront service endpoint>/2020-05-31/connection-function/<connection function ARN>/<connection function id>'. Smithy: CreateConnectionFunction - POST /2020-05-31/connection-function, code 201; output members ConnectionFunctionSummary (httpPayload), Location ('Location' httpHeader) and ETag ('ETag' httpHeader); ConnectionFunctionSummary.Id is @required, target ResourceId @length 1..64, 'The connection function ID', and ConnectionFunctionArn is @required. So the URI's identifying segments must come from the created function's own ARN and Id.
Emulator: authority 'https://127.0.0.1:35843' instead of a service endpoint, and a trailing 'cf_...' function-id segment the replay cannot bind to the created connection function (verdict resource_not_identified). The ARN segment itself (arn:aws:cloudfront::000000000000:connection-function) matches, so again only the authority and the resource-id segment diverge.
Why:      as cause 1 - a client that follows Location to describe/publish the new connection function addresses nothing, and the announced host is not an address the emulator serves.
Fix:      CreateConnectionFunction's response construction (Location derivation) in the cloudfront connection-function component; share the endpoint-authority helper with cause 1 rather than re-deriving from the request host.
Traces:   cloudfront-connection-function-publish-lifecycle#task#1 (1 affected step).

Cause 3 of 5: CreateInvalidationForDistributionTenant's Location header has the same two defects.
AWS:      201 with 'Location: <CloudFront service endpoint>/2020-05-31/distribution-tenant/<Id>/invalidation/<Invalidation.Id>'. Smithy: CreateInvalidationForDistributionTenant - POST /2020-05-31/distribution-tenant/{Id}/invalidation, code 201; output Location on the 'Location' httpHeader plus Invalidation as httpPayload, Invalidation.Id @required.
Emulator: authority 'https://127.0.0.1:40811' and a trailing invalidation-id segment that does not identify the created invalidation (verdict resource_not_identified); the tenant-id segment (dt_YnhSdmG6Nxz9M2BnSLnOc4C12MA) matches on both sides.
Why:      as cause 1, on the multi-tenant invalidation route - the tenant invalidation a client just created cannot be addressed from the URI the create returned.
Fix:      CreateInvalidationForDistributionTenant's response construction in the cloudfront distribution-tenant invalidation component. Re-replay this step separately from cause 1 even if one change fixes both: the two routes build their URIs from different templates (distribution vs distribution-tenant).
Traces:   cloudfront-distribution-tenant-create-and-invalidate#task#5 (1 affected step).

Cause 4 of 5: ListDistributionTenants reports an ETag that is not the tenant's current version.
AWS:      200 whose DistributionTenantList entries each carry that tenant's CURRENT version token, equal to the ETag the tenant's create/get returned and accepted as If-Match by the tenant's update/delete. Smithy: ListDistributionTenants - POST /2020-05-31/distribution-tenants, code 200, output DistributionTenantList (list of DistributionTenantSummary); DistributionTenantSummary.ETag is @required, documented 'The current version of the distribution tenant'. The token's literal text is a per-run value; that it is the SAME token the resource reports elsewhere is the requirement.
Emulator: the summary's ETag is an unrelated value - in a lifecycle fixture whose earlier create/get steps passed, the listing reports 'E1MJV490Q2CKJ1' where the tenant's own version token is expected, so the list projection mints or carries a version that is not the stored tenant's.
Why:      ETag is CloudFront's optimistic-concurrency token. A client that lists tenants and then uses the listed ETag as If-Match on UpdateDistributionTenant/DeleteDistributionTenant is refused 412 PreconditionFailed for a tenant nobody else touched, and a client that diffs ETags to detect change sees spurious drift on every listing.
Fix:      ListDistributionTenants' response projection in the cloudfront distribution-tenant component (and/or the tenant's version bookkeeping in cloudfront state) - project each summary's ETag from the stored tenant's current version, the same source Get/Create serialize.
Traces:   cloudfront-distribution-tenant-lifecycle#task#4 (1 affected step).

Cause 5 of 5: GetPublicKey words a wrong-resource-type public-key id as an absent public key.
AWS:      HTTP 404 whose Error.Message is 'Id format is invalid' - the error CODE and status of the public-key 404 envelope are unchanged (they did not diverge in this cluster), only the sentence identifies the refusal class. Smithy: GetPublicKey - GET /2020-05-31/public-key/{Id}, code 200; input Id @required @httpLabel on a plain string with NO @pattern and NO @length; modeled errors are only AccessDenied(403) and NoSuchPublicKey(404, 'The specified public key doesn't exist.'). Because no malformed-argument error is modeled on this route, AWS keeps the 404 envelope and words the malformed/wrong-resource-type id with the id-form sentence; the recording is what establishes which sentence is selected. Message anatomy: 'Id format is invalid' is FIXED text in full for this class - no id, name, member name or limit is interpolated, so reproducing it verbatim is the whole requirement.
Emulator: answers 404 with Error.Message 'The specified CloudFront public key does not exist.' - the not-found sentence - for an id that is not a public-key id at all, i.e. the id-form branch never runs on this route. This is the exact mirror of the field-level-encryption inversion recorded in 20261201T064113Z-cloudfront-selects-the-id-format-refusal-and-the.md, which does not name GetPublicKey, so both directions of the same dispatch must end up separately decidable.
Why:      the two sentences drive opposite client behavior. 'The specified CloudFront public key does not exist.' tells a caller the key is absent, so create-if-absent logic creates a duplicate key for an id it can never address and idempotent teardown silently swallows a request it never performed; 'Id format is invalid' tells the caller its own id handling is broken. Tests and SDK wrappers that branch on the not-found wording take the wrong branch.
Fix:      GetPublicKey's request validation in the cloudfront public-key component (GET /2020-05-31/public-key/{Id}) - apply the public-key id-form predicate ahead of the state lookup and emit the fixed 'Id format is invalid' sentence, keeping the public-key not-found sentence for a WELL-FORMED id that names no key.
Traces:   cloudfront-get-public-key-wrong-resource-type-id-rejected#task#3 (2 affected steps, also cloudfront-public-key-and-key-group-lifecycle#task#10).

The concrete hosts, ports, ids, ARNs and version tokens quoted above are per-run values and are not themselves requirements. The requirements are: a Location URI whose authority is a resolvable service endpoint and whose final segment is the created resource's own id; a listed ETag equal to the resource's current version; and, for cause 5, the fixed refusal sentence selected by the id's FORM before the state lookup.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true ('/__admin/health answered 200 and the :33159 data listener accepts'), 205 fixtures replayed, 1442 steps, 1365 passed, 75 mismatched, 2 blocked, score 94.7%, 32 divergence clusters. All five clusters below are reported with stub_path empty and owned_by empty (unowned, not blocked by any stub).

Cause 1 - fixture cfdeep-invalidation-pagination-walk, step task#2, CreateInvalidation (201 -> 201; 12 affected steps):
  divergence_key: service=cloudfront|CreateInvalidation|status=201->201|keys=$headers.location
  $headers.location: resource_not_identified
    expected 'https://cloudfront.amazonaws.com/2020-05-31/distribution/E7IYCGPKTANSF3/invalidation/IBM5B2ULLUSKHZAOLO538EHQTE'
    actual   'https://127.0.0.1:38791/2020-05-31/distribution/E7IYCGPKTANSF3/invalidation/IJZ50Z92T9DP3GZNI4PND7H2SV'
  The distribution-id segment is identical on both sides; the authority and the trailing invalidation-id segment are not. The emitted port (38791) is not the emulator's data port (33159) reported by the same replay.
  affected: cfdeep-invalidation-pagination-walk#task#2,#task#3, cloudfront-distribution-create-invalidate-monitor-webacl#task#3, cloudfront-icc-caller-reference-retry-and-conflict#task#2, cloudfront-icc-distribution-identifier-mistakes#task#5, cloudfront-icc-path-format-mistakes#task#5, cloudfront-icc-per-object-batch-too-large#task#3, cloudfront-icc-readback-identifier-and-paging-mistakes#task#2, cloudfront-icc-reference-invalidation-settles-completed#task#2, cloudfront-icc-sdk-batch-construction-mistakes#task#6, cloudfront-invalidation-create-get-list#task#2, cloudfront-invalidation-lifecycle#task#2.

Cause 2 - fixture cloudfront-connection-function-publish-lifecycle, step task#1, CreateConnectionFunction (201 -> 201; 1 affected step):
  divergence_key: service=cloudfront|CreateConnectionFunction|status=201->201|keys=$headers.location
  $headers.location: resource_not_identified
    expected 'https://cloudfront.amazonaws.com/2020-05-31/connection-function/arn:aws:cloudfront::000000000000:connection-function/cf_3Lao2PJV4a8S4gzBsty1rri5cTR'
    actual   'https://127.0.0.1:35843/2020-05-31/connection-function/arn:aws:cloudfront::000000000000:connection-function/cf_lwnQgf8efPuSTisCCC2UXNPjc43'
  The ARN segment matches; the authority and the trailing function-id segment do not.

Cause 3 - fixture cloudfront-distribution-tenant-create-and-invalidate, step task#5, CreateInvalidationForDistributionTenant (201 -> 201; 1 affected step):
  divergence_key: service=cloudfront|CreateInvalidationForDistributionTenant|status=201->201|keys=$headers.location
  $headers.location: resource_not_identified
    expected 'https://cloudfront.amazonaws.com/2020-05-31/distribution-tenant/dt_YnhSdmG6Nxz9M2BnSLnOc4C12MA/invalidation/I7C8ZPV5CUORWZJ8H49T7EODL8'
    actual   'https://127.0.0.1:40811/2020-05-31/distribution-tenant/dt_YnhSdmG6Nxz9M2BnSLnOc4C12MA/invalidation/I7THQC25A0YN0L00PA318JRIWE'
  The tenant-id segment matches; the authority and the trailing invalidation-id segment do not.

Cause 4 - fixture cloudfront-distribution-tenant-lifecycle, step task#4, ListDistributionTenants (200 -> 200; 1 affected step):
  divergence_key: service=cloudfront|ListDistributionTenants|status=200->200|keys=$.ListDistributionTenantsResult.DistributionTenantList.DistributionTenantSummary.ETag
  $.ListDistributionTenantsResult.DistributionTenantList.DistributionTenantSummary.ETag: value_mismatch (expected 'EJZ50Z92T9DP30', got 'E1MJV490Q2CKJ1')
  The earlier create/get steps of the same lifecycle fixture passed, so the tenant's version token is established before this listing; the listing reports a different one.

Cause 5 - fixture cloudfront-get-public-key-wrong-resource-type-id-rejected, step task#3, GetPublicKey (404 -> 404; 2 affected steps, also cloudfront-public-key-and-key-group-lifecycle#task#10):
  divergence_key: service=cloudfront|GetPublicKey|status=404->404|keys=$.ErrorResponse.Error.Message
  $.ErrorResponse.Error.Message: value_mismatch (expected 'Id format is invalid', got 'The specified CloudFront public key does not exist.')
  Status and Error.Code did not diverge; only the sentence did.

Model evidence (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json):
  CreateInvalidation - POST /2020-05-31/distribution/{DistributionId}/invalidation, code 201; output {Location -> httpHeader 'Location', Invalidation -> httpPayload}; Invalidation.Id @required ('The identifier for the invalidation request. For example: IDFDVBD632BHDS5').
  CreateConnectionFunction - POST /2020-05-31/connection-function, code 201; output {ConnectionFunctionSummary -> httpPayload, Location -> httpHeader 'Location', ETag -> httpHeader 'ETag'}; ConnectionFunctionSummary.Id @required (ResourceId, @length 1..64), ConnectionFunctionArn @required.
  CreateInvalidationForDistributionTenant - POST /2020-05-31/distribution-tenant/{Id}/invalidation, code 201; output {Location -> httpHeader 'Location', Invalidation -> httpPayload}.
  ListDistributionTenants - POST /2020-05-31/distribution-tenants, code 200; output DistributionTenantList (list of DistributionTenantSummary); DistributionTenantSummary.ETag @required, doc 'The current version of the distribution tenant'.
  GetPublicKey - GET /2020-05-31/public-key/{Id}, code 200; input Id @required @httpLabel, plain string with no @pattern and no @length; modeled errors ONLY AccessDenied(403) and NoSuchPublicKey(404, doc 'The specified public key doesn't exist.') - no malformed-argument error is modeled on this route, which is consistent with AWS keeping the 404 envelope and wording the refusal 'Id format is invalid'.

Message anatomy (cause 5): 'Id format is invalid' is fixed text in full for its class - nothing from the request or from emulator state is interpolated - so it is reproducible verbatim and no recorded id is part of the requirement.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from that checkout; replay the wire corpus with replay_wire_corpus (trace set simparity-wire-aws-v1).
2. Cause 1 (representative): replay fixture cfdeep-invalidation-pagination-walk and inspect step task#2 - POST /2020-05-31/distribution/{DistributionId}/invalidation. Read the Location response header and compare it with the Invalidation.Id in the same response's body: the authority is the inbound socket (127.0.0.1:<random port>, not even the emulator's data port) and the final path segment does not identify the invalidation that was just created. Then GET that Location to confirm it addresses no invalidation.
3. Cause 2: replay cloudfront-connection-function-publish-lifecycle, step task#1 - POST /2020-05-31/connection-function; compare the Location header's trailing 'cf_...' segment with ConnectionFunctionSummary.Id in the body and check the authority.
4. Cause 3: replay cloudfront-distribution-tenant-create-and-invalidate, step task#5 - POST /2020-05-31/distribution-tenant/{Id}/invalidation; same comparison against Invalidation.Id. Re-replay this separately from cause 1 - it is a different URI template.
5. Cause 4: replay cloudfront-distribution-tenant-lifecycle through step task#4 - create a tenant, note the ETag its create/get returns, then POST /2020-05-31/distribution-tenants and read DistributionTenantSummary.ETag for the same tenant; the two differ. Positive control: feed the LISTED ETag back as If-Match to UpdateDistributionTenant/DeleteDistributionTenant - it must be accepted, not refused 412.
6. Cause 5: replay cloudfront-get-public-key-wrong-resource-type-id-rejected, step task#3 - GET /2020-05-31/public-key/{Id} with an id of a different CloudFront resource type. The emulator answers 404 'The specified CloudFront public key does not exist.'; AWS answers 404 with Error.Message 'Id format is invalid' (same status, same error code). Reproduced again by cloudfront-public-key-and-key-group-lifecycle#task#10. Positive control: GET the same route with a WELL-FORMED public-key id that names no key - that must keep the public-key not-found sentence, so the fix must distinguish the two branches rather than swap the sentences.
7. Confirm the modeled contract with smithy_query(query='operation', operation='CreateInvalidation,CreateConnectionFunction,CreateInvalidationForDistributionTenant,ListDistributionTenants,GetPublicKey', model_path='services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json') and smithy_query(query='shape', shape='DistributionTenantSummary,NoSuchPublicKey,Invalidation,ConnectionFunctionSummary').
8. Re-replay all five representative steps (cfdeep-invalidation-pagination-walk#task#2, cloudfront-connection-function-publish-lifecycle#task#1, cloudfront-distribution-tenant-create-and-invalidate#task#5, cloudfront-distribution-tenant-lifecycle#task#4, cloudfront-get-public-key-wrong-resource-type-id-rejected#task#3) plus the 12-step CreateInvalidation cluster; all five causes must close before submitting.

## Resolution

Cause 5 FIXED (both of its fixtures replay green and the replay reports its key `fixed`);
causes 1-4 DECLINED as per-run, server-generated values, each with the rule it is about
already pinned by this crate's suites.

- Cause 5: the one admission check the four `Id`-addressed public key operations go through
  (`src/state/path_identifiers.rs::unresolved_public_key`, through
  `src/state/identity.rs::is_issued_for_another_kind`) now reads BOTH ways a submitted value
  is written as an identifier this service issued for another KIND: a value of the identifier
  alphabet that claims a namespace of the letter mint a public key's identifiers are not
  issued in (another kind's namespace letter, or the public key's own letter over a body of a
  width no identifier of it is issued at), and a value written in the form a kind of another
  MINT is issued in (the UUID the key groups and policy kinds are keyed by, the namespace
  label over an opaque or token body the tenants, connection groups, connection functions,
  VPC origins and trust stores carry, the Anycast static IP list's own form). Every other
  value — a value of the alphabet under a letter no kind issues under, one carrying lower
  case or a separator, a name, a word — still goes through to the store, whose miss keeps the
  absent-key sentence. The two branches are pinned apart over all four operations by the new
  `tests/all/public_key_id_of_another_kinds_namespace.rs` and by the suites whose rows this
  change moved (`public_key_id_form_boundary`, `public_key_absent_id_one_sentence`,
  `public_key_id_is_resolved_against_the_store`, `public_key_read_resolves_each_minted_id`,
  `refusal_message_fidelity`, `read_by_id_admission_before_lookup`,
  `path_identifier_refused_only_as_another_kinds`,
  `uuid_form_identifier_names_another_kinds_record`).
- Causes 1-3 DECLINED: the announced URI is already the created resource's own path under the
  endpoint the request REACHED, terminated by the identifier that same response publishes
  (`state::announced_url`, `state::location_uri`), pinned by
  `tests/all/create_location_header.rs` (CreateInvalidation), `announced_location_identifier.rs`
  (CreateConnectionFunction's ARN and the tenant invalidation's nested id) and
  `announced_location_uri.rs` / `announced_location_on_a_served_endpoint.rs` (the authority).
  What still differs is the minted id in the final segment: a per-run, server-generated value.
  The recorded expectation for it is identical across replays of two different mints (the
  resolved 20261109T120741Z issue quotes the same expected invalidation id against a
  14-character actual, this one against a 26-character actual), so it is the recording's own
  id rather than a value the replay binds, and no implementation can match it without fitting
  that one recording. The authority this issue asks for — AWS's published control-plane host —
  is what that same resolved issue reported as a defect (verdict `host_not_own`: the emulator
  announced an address it does not serve), and announcing a URI a caller cannot reach is what
  this tree's convention forbids.
- Cause 4 DECLINED: a tenant's version token lives in ONE field of its record, minted only by
  the calls that change the tenant, and every projection that reports an `ETag` — both
  listings' summary (`store::distribution_tenant_summary`), the tenant's own read, its create,
  its update and its web ACL association — reads that field;
  `tests/all/tenant_listing_version_token.rs`,
  `tests/all/tenant_version_token_is_minted_by_a_write.rs` and
  `tests/all/tenant_listed_version_token_is_the_delete_precondition.rs` pin the listed token
  against the tenant's own read and against the `If-Match` of its update and its delete. What
  remains is the TEXT of the token, which this service generates per run; the recorded
  expectation has been the same literal across four replays spanning very different code
  bases while the emulator's value tracked its own mint, which is what a recorded per-run
  value looks like.
