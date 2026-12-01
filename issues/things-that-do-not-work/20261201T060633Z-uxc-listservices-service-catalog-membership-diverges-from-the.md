Issue-Source: trace-sweep-divergence
Issue-Trace: uxc-catalog-list-services
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: uxc-catalog-list-services
Issue-Shape-Id: com.amazonaws.uxc#AWSAccountUXSetting
Issue-Key: uxc|ListServices|2xx->2xx|$.services[*]
Issue-Commit: 3780f55d7291c73583221fe63f60adadb2a5ca8b

# uxc ListServices service catalog membership diverges from the recorded catalog

> _Note: this issue was identified against the code base at commit `3780f55d7291c73583221fe63f60adadb2a5ca8b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListServices

## Description
Cause 1 of 1: the identifier set `ListServices` enumerates (and, through the same list, the set `UpdateAccountCustomizations` admits as `visibleServices` values) is not the catalog AWS publishes.

AWS: `ListServices` (GET /v1/services, restJson1, success 200) "Returns a paginated list of Amazon Web Services service identifiers that you can use as values for the visibleServices setting in UpdateAccountCustomizations" (Smithy: ListServices doc). The model constrains only shape, not membership: `ListServicesOutput.services` -> `ServiceList` @length(max 500), member `Service` @length(1,64) @pattern ^[a-z0-9]+(-[a-z0-9]+)*$; pagination is `inputToken/outputToken nextToken`, `items services`. Which identifiers the catalog CONTAINS is therefore recorded behavior only: the recorded 200 response for this listing is the statement of the published catalog, and it publishes exactly one spelling per service home. The recording contains `sustainability` and `transform`, and it does NOT contain a second spelling for services the emulator double-lists (e.g. it publishes `ds`, `elasticfilesystem`, `elasticmapreduce`, `mq`, `ssm`, `sso`, `scn` but not the sibling spellings `directoryservice`, `efs`, `elasticmapreduce`'s `emr`, `amazon-mq`, `systems-manager`, `singlesignon`, `supplychain`).

Emulator: the handler pages over a hard-coded seed (`SEED_SERVICE_CATALOG`, sorted and de-duplicated into `service_catalog` at state construction) whose membership differs from the recording at 33 array positions of the same HTTP 200 body. It OMITS two published identifiers — `sustainability` and `transform` — and PUBLISHES ~31 identifiers the recording does not, among them `amazon-mq`, `billing`, `budgets`, `clouddirectory`, `datapipeline`, `deadline-cloud`, `deepracer`, `directoryservice`, `efs`, `elastictranscoder`, `emr`, `fis`, `fms`, `freertos`, `gamelift`, `qbusiness`, `qldb`, `quicksight`, `redshift-serverless`, `robomaker`, `rolesanywhere`, `route53resolver`, `scheduler`, `shield`, `simspaceweaver`, `singlesignon`, `supplychain`, `systems-manager`, `vpc-lattice`, `waf`. The status, the envelope and the paging mechanics all match; only the catalog's membership (and therefore each page's contents and the offsets its `nextToken` names) is wrong.

Why: a console-style client asks `ListServices` for the legal values of `visibleServices`, so it is told about services that do not exist in the published catalog and is never told about `sustainability` and `transform`. Worse, the same list is the ADMISSION list: `ComAmazonawsUxcAwsaccountuxsettingState::is_catalog_service` binary-searches it to validate `UpdateAccountCustomizations.visibleServices`, so setting a legitimate published identifier (`sustainability`, `transform`) is refused with HTTP 400 `ValidationException` where AWS stores it and returns 200, while an identifier AWS would refuse is accepted. Because the catalog is also what offset-bearing page tokens index, every page boundary a paging client walks lands on different elements than AWS's.

Fix: the seeded catalog data in this service's state — `SEED_SERVICE_CATALOG` in services/service-com-amazonaws-uxc-awsaccountuxsetting/src/state.rs — must be reconciled with the recorded catalog: add `sustainability` and `transform`, and drop the duplicate/unpublished spellings listed above, keeping the single spelling per service home that the recording publishes. No handler change is needed: ops/list_services.rs pages the catalog correctly once its membership is right, and `is_catalog_service` then admits exactly the discoverable identifiers.

Traces: uxc-catalog-list-services#task#1 (ListServices, expected 200 / actual 200, body `$.services` differs at 33 positions, e.g. `$.services[206]` expected 'sustainability' got 'scn'; `$.services[212]` expected 'transform' got 'securitylake'; `$.services[6]` extra 'amazon-mq'; `$.services[31]` extra 'billing').

## Evidence
Replay of fixture `uxc-catalog-list-services`, step `task#1` (GET /v1/services, ListServices): verdict mismatch, expected_status 200, actual_status 200, body divergence on `$.services`.

Expected vs actual, as reported by the replay (33 differing paths):
- `$.services[206]`: missing — expected 'sustainability', got 'scn'
- `$.services[212]`: missing — expected 'transform', got 'securitylake'
- `$.services[6]`: extra — expected 'amplify', got 'amazon-mq'
- `$.services[31]`: extra — expected 'biodiscovery', got 'billing'
- `$.services[35]`: extra — expected 'chime', got 'budgets'
- `$.services[43]`: extra — expected 'cloudsearch', got 'clouddirectory'
- `$.services[68]`: extra — expected 'detective', got 'datapipeline'
- `$.services[73]`: extra — expected 'docdb', got 'deadline-cloud'
- `$.services[74]`: extra — expected 'drs', got 'deepracer'
- `$.services[79]`: extra — expected 'ecr', got 'directoryservice'
- `$.services[89]`: extra — expected 'entityresolution', got 'efs'
- `$.services[95]`: extra — expected 'firehose', got 'elastictranscoder'
- `$.services[98]`: extra — expected 'frauddetector', got 'emr'
- `$.services[107]`: extra — expected 'guardduty', got 'fis'
- `$.services[109]`: extra — expected 'healthlake', got 'fms'
- `$.services[112]`: extra — expected 'infrastructure-composer', got 'freertos'
- `$.services[114]`: extra — expected 'iot', got 'gamelift'
- `$.services[182]`: extra — expected 'sagemaker', got 'qbusiness'
- `$.services[184]`: extra — expected 'secretsmanager', got 'qldb'
- `$.services[186]`: extra — expected 'securityagent', got 'quicksight'
- `$.services[191]`: extra — expected 'servicecatalog', got 'redshift-serverless'
- `$.services[197]`: extra — expected 'snowball', got 'robomaker'
- `$.services[198]`: extra — expected 'sns', got 'rolesanywhere'
- `$.services[201]`: extra — expected 'ssm', got 'route53resolver'
- `$.services[205]`: extra — expected 'support', got 'scheduler'
- `$.services[219]`: extra — expected 'wickr', got 'shield'
- `$.services[221]`: extra — expected 'workmail', got 'simspaceweaver'
- `$.services[222]`: extra — expected 'workspaces', got 'singlesignon'
- `$.services[231]`, `$.services[234]`, `$.services[243]`, `$.services[244]`, `$.services[252]`: extra — expected None, got 'supplychain', 'systems-manager', 'vpc-lattice', 'waf', (one further tail entry)

Source of the emulated values: services/service-com-amazonaws-uxc-awsaccountuxsetting/src/state.rs, `SEED_SERVICE_CATALOG` (lines 222-476), consumed by services/service-com-amazonaws-uxc-awsaccountuxsetting/src/ops/list_services.rs line 267 (`state.lock().service_catalog.clone()`), and by `is_catalog_service` (state.rs lines 526-530) as the `visibleServices` admission list.

The divergence is purely in catalog membership: the request is unpaginated, the HTTP status (200) and the `services`/`nextToken` envelope match, and the other 34 steps of the corpus pass.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus `simparity-wire-aws-v1`.
2. Replay fixture `uxc-catalog-list-services`, step `task#1`: a signed GET of `/v1/services` against the uxc endpoint (ListServices, no `maxResults`/`nextToken`).
3. Compare the 200 response body's `services` array element-by-element with the recorded one: the emulator's array omits `sustainability` and `transform` and carries ~31 identifiers the recording does not (`amazon-mq`, `billing`, `budgets`, `clouddirectory`, `datapipeline`, `deadline-cloud`, `deepracer`, `directoryservice`, `efs`, `elastictranscoder`, `emr`, `fis`, `fms`, `freertos`, `gamelift`, `qbusiness`, `qldb`, `quicksight`, `redshift-serverless`, `robomaker`, `rolesanywhere`, `route53resolver`, `scheduler`, `shield`, `simspaceweaver`, `singlesignon`, `supplychain`, `systems-manager`, `vpc-lattice`, `waf`, ...).
4. Knock-on check on the same catalog: call `UpdateAccountCustomizations` (PATCH /v1/account-customizations) with `visibleServices: ["sustainability"]` or `["transform"]` — the emulator answers HTTP 400 `ValidationException` because the identifier is not in its seeded catalog, where the published catalog contains it; conversely `visibleServices: ["systems-manager"]` is accepted though the published catalog does not list it.
