Issue-Source: trace-sweep-divergence
Issue-Trace: resiliencehubv2-system-lifecycle
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: resiliencehubv2-system-lifecycle resiliencehubv2-system-validation-and-conflict-errors resiliencehubv2-test-run-stop-refusals resiliencehubv2-test-sources-filter-and-partial-removal
Issue-Shape-Id: com.amazonaws.resiliencehubv2#NGRHServiceCore
Issue-Key: resiliencehubv2|CreateSystem|2xx->2xx|$.system.systemId
Issue-Key: resiliencehubv2|CreateService|2xx->2xx|$.service.serviceArn
Issue-Commit: 88c4bacf47b67d18a963cd737a089cffb54f9d8c

# resiliencehubv2 mints resource identifiers as bare UUIDs instead of AWS's <name>:<id> form (CreateSystem systemId, CreateService serviceArn)

> _Note: this issue was identified against the code base at commit `88c4bacf47b67d18a963cd737a089cffb54f9d8c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSystem

## Description
TWO net-new root causes in resiliencehubv2, both the SAME fault seen on two creates: every identifier this crate mints is a bare version-4 UUID, while the identifiers AWS hands out for Resilience Hub v2 resources carry the resource's NAME plus a short minted suffix. This bundle contains 2 causes (Cause 1 of 2 .. Cause 2 of 2); a fixer must close BOTH and must re-replay BOTH fixture steps named under Traces, not only the representative step in the front matter.

Related issues, none of which covers these wire steps: 20261127T144128Z-resiliencehubv2-createservice-mints-servicearn-as-service-uuid-instead.md describes the same fault as Cause 2 but is a BEHAVIORAL issue (Issue-Corpus: simparity-behavioral-aws-v1) carrying NO wire replay key, so the fixture steps below stay un-gated by it. The RESOLVED issues 20261116T044615Z-resiliencehubv2-4-net-new-causes-system-lifecycle-existence.md (cause 4) and 20261120T152202Z-resiliencehubv2-user-journey-and-system-responses-diverge-refusal.md (cause 4) both attempted Cause 1 below by changing the UUID version nibble; the shaped assertion still fails, so the value CLASS — not the UUID version — is what diverges. A resolved issue never covers a live failure.

Cause 1 of 2: CreateSystem mints a `system.systemId` that is not in the value class the recorded CreateSystem response uses (fixture resiliencehubv2-system-lifecycle, step task#1; cluster also covers resiliencehubv2-system-validation-and-conflict-errors#task#2).
AWS: Smithy System$systemId targets SystemId (@length 1..255, @pattern ^\S{1,255}$, doc "System ID for cross-account use without exposing account structure"); CreateSystem (POST /v2/create-system, success 200) returns the @required `system` member. The model does not pin the id's internal layout, so for the layout this is recorded behavior only: the fixture asserts the SHAPE of $.system.systemId and not a literal value (the replay prints the expectation as '<shaped-not-asserted>'), so no per-run id is being required. What the recording does establish is that the recorded id is NOT a hyphenated 36-character 8-4-4-4-12 UUID: two previous fixes made the emulator mint a well-formed lower-case version-4 UUID and the shaped assertion still fails. The sibling recorded evidence for this same service's identifiers says what the class is: the recorded CreateService response's serviceArn resource segment is `service/<requested name>:<6 lower-case alphanumerics>` (the behavioral recording asserts re.fullmatch(arn:aws:resiliencehub:<region>:<account>:service/<name>:[a-z0-9]{6})), and this corpus's own negative probe addresses a resource segment of exactly that form (`service/fake:ffffff`). Hypothesis: a system's identifier follows the same template — `<system name>:<6 lower-case alphanumerics>`, with the system ARN's resource segment being `system/<that same id>`. Both parts are template, not literals: the name comes from the request and the suffix is minted fresh per create, so re-creating a system under a previously used name yields a different id.
Emulator: CreateSystem answers 200 but with `system.systemId` = a bare lower-case version-4 UUID, e.g. the replay's '7e85a55e-9877-4e26-898b-e5c8ab704a71' (that value is one run's fill, not a requirement) — no name segment and no short suffix. The id comes from services/service-com-amazonaws-resiliencehubv2-ngrhservicecore/src/state/systems.rs mint_system_arn, which calls the crate's single mint_uuid and uses the same string for the ARN's resource segment.
Why: the systemId is the handle a client, an IaC template or an operator tool carries a system by across accounts (the member exists precisely so a system can be named without exposing its account). A client that derives the system's name from the id, matches an id or ARN against an IAM resource pattern such as arn:aws:resiliencehub:*:*:system/<name>:*, or correlates a log line or an event back to a named system gets nothing usable from the emulator: the name is absent from the identifier entirely, so name-scoped matching and id-aware parsing behave differently against the emulator than against AWS.
Fix: the minted-id path in the service's state module — services/.../src/state/systems.rs mint_system_arn (and the shared generator it calls, src/state.rs mint_uuid), so a created system's id is minted in the recorded value class, keeping the id and the ARN's resource segment identical as they are today; the ARN-shape/ARN-parsing path that reads a system's resource segment back (src/state/arn_shape.rs, src/state/not_found.rs arn_resource_id) must accept the colon in the new segment so GetSystem/UpdateSystem/DeleteSystem and the associatedSystems resolution still resolve.
Traces: resiliencehubv2-system-lifecycle#task#1 (cluster also covers resiliencehubv2-system-validation-and-conflict-errors#task#2).

Cause 2 of 2: CreateService mints a `service.serviceArn` whose resource segment is a bare UUID instead of `service/<name>:<id>` (fixture resiliencehubv2-test-run-stop-refusals, step setup#2; cluster also covers resiliencehubv2-test-sources-filter-and-partial-removal#setup#5).
AWS: Smithy CreateService (POST /v2/create-service, success 200) returns the @required `service` (Service$serviceArn -> Arn, @length min 31, the generic ^arn:(aws|aws-cn|aws-iso|aws-iso-[a-z]{1}|aws-us-gov):...:[0-9]{12}:[A-Za-z0-9/][A-Za-z0-9:_/+.-]{0,1023}$ pattern) and takes `name` as EntityName (@length 2..60, @pattern ^[A-Za-z0-9][A-Za-z0-9_\-]{1,59}$), documented "Resource name (used in ARN — no spaces allowed)"; the model's IamServiceResource fixes the resource-type token as `service`. The generic Arn pattern admits any resource segment, so the segment's layout is recorded behavior only: the recording shows arn:aws:resiliencehub:<region>:<account>:service/<name>:<6 lower-case alphanumerics>, where <name> is the request's name and the suffix is minted per create. The fixture asserts the SHAPE of $.service.serviceArn, not a literal value.
Emulator: CreateService answers 200 with serviceArn = arn:aws:resiliencehub:<region>:<account>:service/<uuid> — the replay's 'arn:aws:resiliencehub:us-west-2:000000000000:service/6fb34400-e023-41cf-b3c2-09099f73ed46' is one run's fill of that wrong template. Source: src/state.rs mint_service_arn, which formats `service/{mint_uuid(region)}` and never interpolates the request's name.
Why: the serviceArn is the service's identity and the only handle clients, IAM policies, CloudFormation templates and operator tooling have for it. Deriving the service name from the ARN, matching an ARN against an IAM resource pattern such as arn:aws:resiliencehub:*:*:service/<name>:*, or correlating an event ARN back to a named service all fail against the emulator, and tests pinned to AWS's ARN form fail for a reason unrelated to the behavior under test.
Fix: the service ARN minting path — src/state.rs mint_service_arn must interpolate the request's `name` plus a freshly minted short suffix instead of a UUID — together with the ARN-parsing/resolution path that reads a service's resource segment back (GetService / UpdateService / DeleteService / PutTestSources / ListTestSources / CreateTest all resolve by ARN) and the ARN-shape validation that decides whether an ARN names a `service` resource, which must accept a resource segment containing the colon.
Traces: resiliencehubv2-test-run-stop-refusals#setup#2 (cluster also covers resiliencehubv2-test-sources-filter-and-partial-removal#setup#5).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true (/__admin/health 200, the data listener accepts), 15 fixtures replayed, 155 steps — 122 passed, 26 mismatched, 7 blocked, score 78.7%, bootstrap_signal=false, 5 divergence clusters. The two clusters below carry no stub_path and no owned_by.

Cause 1 — fixture resiliencehubv2-system-lifecycle, step task#1, operation CreateSystem, verdict mismatch, expected_status 200 / actual_status 200:
  divergence_key: service=resiliencehubv2|CreateSystem|status=200->200|keys=$.system.systemId
  affected: resiliencehubv2-system-lifecycle#task#1, resiliencehubv2-system-validation-and-conflict-errors#task#2 (affected_count 2)
  Expected (AWS recording): $.system.systemId in the recorded value class (shape asserted, value not).
  Actual (emulator): detail "$.system.systemId: value_mismatch (expected '<shaped-not-asserted>', got '7e85a55e-9877-4e26-898b-e5c8ab704a71')" — a well-formed lower-case version-4 UUID (third group '4e26', fourth group '898b'), so the version-nibble change made for resolved issues 20261116T044615Z and 20261120T152202Z did not satisfy the assertion. Note that $.system.systemArn is NOT reported diverging in this cluster, so the ARN's own assertion is coarser than the id's; the id and the ARN resource segment must stay identical.
  Source: services/service-com-amazonaws-resiliencehubv2-ngrhservicecore/src/state/systems.rs:303-311 (mint_system_arn: `let system_id = super::mint_uuid(region)` and `format!("{SYSTEM_RESOURCE}/{system_id}")`), fed by src/state.rs:740-768 (mint_uuid, UUID_VERSION = 0x40 at src/state.rs:731). Call site: src/ops/create_system.rs:236.

Cause 2 — fixture resiliencehubv2-test-run-stop-refusals, step setup#2, operation CreateService, verdict mismatch, expected_status 200 / actual_status 200:
  divergence_key: service=resiliencehubv2|CreateService|status=200->200|keys=$.service.serviceArn
  affected: resiliencehubv2-test-run-stop-refusals#setup#2, resiliencehubv2-test-sources-filter-and-partial-removal#setup#5 (affected_count 2)
  Expected (AWS recording): $.service.serviceArn in the recorded value class — arn:aws:resiliencehub:<region>:<account>:service/<requested name>:[a-z0-9]{6} (shape asserted, value not).
  Actual (emulator): detail "$.service.serviceArn: value_mismatch (expected '<shaped-not-asserted>', got 'arn:aws:resiliencehub:us-west-2:000000000000:service/6fb34400-e023-41cf-b3c2-09099f73ed46')" — a bare UUID resource segment with no name and no short suffix (that uuid, account and region are one run's values, not requirements).
  Source: services/service-com-amazonaws-resiliencehubv2-ngrhservicecore/src/state.rs:702-708 (mint_service_arn) and src/state.rs:740-768 (mint_uuid).

Corroborating recorded evidence for the value class (both outside this corpus's shaped expectations): the behavioral check resiliencehubv2.put-test-sources-rejects-success-alarm-the-invoker-role-cannot-read asserts re.fullmatch(rf"arn:aws:resiliencehub:{ctx.region}:{ctx.account}:service/{svc_name}:[a-z0-9]{{6}}", serviceArn); and this wire corpus's CreateUserJourney negative step supplies a bogus systemArn whose resource segment is 'service/fake:ffffff'.

Model evidence (services/service-com-amazonaws-resiliencehubv2-ngrhservicecore/smithy-model/com-amazonaws-resiliencehubv2-ngrhservicecore.json, service NGRHServiceCore, sdkId resiliencehubv2, protocol restJson1): CreateSystem POST /v2/create-system -> @required system (System$systemId -> SystemId @length 1..255 @pattern ^\S{1,255}$, @required; System$systemArn -> Arn @required); CreateService POST /v2/create-service -> @required service (Service$serviceArn -> Arn @required); CreateSystem/CreateService input `name` -> EntityName @length 2..60 @pattern ^[A-Za-z0-9][A-Za-z0-9_\-]{1,59}$.

## Steps to Reproduce
Prerequisites: clone the repo, build and boot the emulator from this checkout, point an AWS SDK client for resiliencehubv2 at it.

Cause 1 (resiliencehubv2-system-lifecycle#task#1, also resiliencehubv2-system-validation-and-conflict-errors#task#2):
1. CreateSystem(name=<a valid EntityName>).
2. Read system.systemId (and the resource segment of system.systemArn) from the 200 response.
   Expected: an identifier in the recorded class — the requested name, a colon, and a freshly minted 6-character lower-case alphanumeric suffix; the ARN's resource segment is system/<that id>.
   Actual: a bare lower-case version-4 UUID such as 7e85a55e-9877-4e26-898b-e5c8ab704a71, with the name nowhere in the id.

Cause 2 (resiliencehubv2-test-run-stop-refusals#setup#2, also resiliencehubv2-test-sources-filter-and-partial-removal#setup#5):
1. iam.create_role(RoleName=<role>, AssumeRolePolicyDocument=<trust policy allowing resiliencehub.amazonaws.com to sts:AssumeRole>).
2. CreateService(name=<a valid EntityName>, regions=[<region>], permissionModel={"invokerRoleName": <role>}).
3. Read service.serviceArn from the 200 response.
   Expected: arn:aws:resiliencehub:<region>:<account>:service/<requested name>:<6 lower-case alphanumerics>.
   Actual: arn:aws:resiliencehub:<region>:<account>:service/<version-4 UUID>.

Re-replay BOTH steps named above (resiliencehubv2-system-lifecycle#task#1 and resiliencehubv2-test-run-stop-refusals#setup#2) to confirm the fix.
