Issue-Severity: CRITICAL
Issue-Gap-Class: missing
Issue-Commit: 4266016f8d20ff5e2ed9d64d4334bc7bfd142bfd

# Bootstrap the AppMonetization emulator

_Filed: 2026-11-30T02:50:17Z_
_Operation: service-com-amazonaws-appmonetization-awsmonetizationaifrontend | Class: missing_

> _Note: this issue was identified against the code base at commit `4266016f8d20ff5e2ed9d64d4334bc7bfd142bfd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every one of the 48 operations in this crate is an unmodified scaffold that answers HTTP 501 `NotImplemented` and holds no state, so no client workflow works at all. Implement a FIRST, SMALL slice: the app + plan draft/publish lifecycle, statefully, so a realistic client script runs end-to-end. Operations not listed here stay 501 and will be filed as individual gap issues later.

### Happy path to implement (in order)

1. **CreateApp** — `POST /apps` (restJson1). Input: `name` (required), `description`, `clientToken` (@idempotencyToken), `tags`, `costTracking`. Output: `app` (App, required). Mint a unique `appId` matching `^[A-Za-z0-9_-]+$` (len 1..64) and an `arn` of the form `arn:aws:appmonetization:<region>:<account>:apps/<appId>`; store `name`, `description`, `tags`, `status=ACTIVE`, `createdAt=now`. Honour the modelled idempotency: "This operation is idempotent: a repeated request with the same clientToken returns the app created by the original request." — a repeat with the same `clientToken` must return the SAME stored app (same `appId`), not a new one.
2. **GetApp** — `GET /apps/{appId}`. Output `app` must be read back from the store and equal what CreateApp returned (same `appId`, `name`, `description`, `status`, `createdAt`, `arn`). An unknown `appId` → `ResourceNotFoundException` (HTTP 404).
3. **CreatePlan** — `POST /apps/{appId}/plans`. Input: `definition` (PlanDefinition: `name`, `billingCycle`, `subscriptionPrice` required; `description`, `includedQuotas`, `taxCode`, `paymentFailurePolicy`), `clientToken`, `tags`. Output: `plan` (Plan). Mint a server-generated `planId` matching `^[a-z0-9-]+$`, store the full `definition` verbatim, set `createdAt`/`updatedAt`, `arn`, and place the plan on the app's **DRAFT** offering (`stage=DRAFT`). Unknown `appId` → `ResourceNotFoundException`.
4. **ListPlans** — `GET /apps/{appId}/plans?stage=&maxResults=&nextToken=`. Output `plans` (list<Plan>, required) + `nextToken`. Must return the plans actually stored for that app, filtered by the `stage` query (DRAFT vs PUBLISHED), honouring `maxResults` (1..100) and returning/consuming an opaque `nextToken` so a second page continues where the first stopped. An immediately-after-CreatePlan `ListPlans?stage=DRAFT` must contain the new `planId`; `stage=PUBLISHED` must NOT contain it until publish.
5. **PublishDraft** — `POST /apps/{appId}/publish`. Output `app`. Atomically copy the app's draft offering (plans and metrics) to the published offering, so after publish `ListPlans?stage=PUBLISHED` returns the plan created in step 3 and `GetPlan` reports `stage=PUBLISHED`. The draft stays as-is for further edits.
6. **DeleteApp** — `DELETE /apps/{appId}`. Output: `appId`, `status` (ACTIVE|DELETED, required), `arn`. Must enforce the modelled rule "If the app's published offering still has plans or metrics, the request fails with a `ConflictException`" — i.e. after step 5 a delete must 409 until the published plans are archived; and "Deleting an app that no longer exists returns a `ResourceNotFoundException`". On success remove the app (and its plans/metrics/tags) from the store and return `status=DELETED`; a subsequent GetApp must 404.

Every one of these six must compute its response from the persisted store reached through `crate::state::service_state(&*self.engine)` — no canned bodies, no echoing the request back, no minting an identifier that is never stored. A create followed by a read must return what was created, and a delete followed by a read must 404.

## State Model

In `src/state.rs` (`ComAmazonawsAppmonetizationAwsmonetizationaifrontendState`):

- `apps: HashMap<String /*appId*/, AppRecord>` where
  `AppRecord { app_id: String, name: String, description: Option<String>, status: AppStatus /*ACTIVE|DELETED*/, created_at: Timestamp, arn: String, tags: HashMap<String,String>, cost_tracking: Option<CostTrackingConfiguration>, draft: Offering, published: Offering }`
- `Offering { plans: BTreeMap<String /*planId*/, PlanRecord>, metrics: BTreeMap<String /*metricId*/, MetricRecord> }` — one DRAFT and one PUBLISHED offering per app; `PublishDraft` replaces `published` with a clone of `draft`.
- `PlanRecord { app_id: String, plan_id: String, definition: PlanDefinition, created_at: Timestamp, updated_at: Timestamp, arn: String, tags: HashMap<String,String> }` (`stage` is derived from which `Offering` holds it, not stored twice).
- `MetricRecord { app_id, metric_id, name, description, event_type, unit_name, definition: MetricDefinition, arn, tags }` — created only as the offering container for publish in this slice (CreateMetric itself may stay stubbed).
- `idempotency: HashMap<String /*clientToken*/, String /*created resource id*/>` — backs CreateApp/CreatePlan `@idempotencyToken` replay, and the `IdempotencyConflictException` when the same token arrives with a different body.
- `next_id: u64` counters (or a deterministic generator) used to mint `appId` / `planId` so IDs are unique within the store and never reused.

BTreeMap ordering gives ListPlans a stable order for pagination; the `nextToken` should encode the last returned key, not an index into a re-shuffled list.

## Evidence

All 48 handlers are unmodified scaffolds: `grep -rl '^//! SCAFFOLDED, NOT IMPLEMENTED:' src/ops/` matches every file, e.g. `services/service-com-amazonaws-appmonetization-awsmonetizationaifrontend/src/ops/create_app.rs:4`: "//! SCAFFOLDED, NOT IMPLEMENTED: this operation answers HTTP 501 `NotImplemented` and", and the same line at `src/ops/get_app.rs:4`, `src/ops/create_plan.rs:4`, `src/ops/list_plans.rs:4`, `src/ops/publish_draft.rs:4`, `src/ops/delete_app.rs:4`.

README.md:38-42 confirms the scaffold contract: "Every generated stub starts out **scaffolded, not implemented**: it is fully typed and registered, and it answers **HTTP 501 `NotImplemented`** until you write it. It deliberately does not return an empty success".

Contracts for the slice, from OPERATIONS.md (`services/service-com-amazonaws-appmonetization-awsmonetizationaifrontend/OPERATIONS.md`):
- line 48-52 CreateApp: "**Route:** `POST /apps -> 200`", "**Traits:** @idempotent", "**Input:** `name` (string, len 1..128, ..., required), `description` ..., `clientToken` (... @idempotencyToken), `tags` (map<string,string>, len 0..50), `costTracking` (CostTrackingConfiguration)", "**Output:** `app` (App, required)".
- line 129-133 GetApp: "`GET /apps/{appId} -> 200`", "**Output:** `app` (App, required)", errors include "`ResourceNotFoundException (HTTP 404)`".
- line 91-94 CreatePlan: "`POST /apps/{appId}/plans -> 200`", "**Input:** `appId` ... `definition` (PlanDefinition, required), `clientToken` ..., `tags` ...", "**Output:** `plan` (Plan, required)".
- line 272-276 ListPlans: "**Traits:** @paginated(inputToken=nextToken, outputToken=nextToken, items=plans), @readonly", "**Input:** ... `stage` (PlanStage, one of: DRAFT | PUBLISHED, @httpQuery(stage)), `maxResults` (integer, range 1..100, @httpQuery(maxResults)), `nextToken` ...", "**Output:** `plans` (list<Plan>, len ..100, required), `nextToken` (string)".
- line 304-307 PublishDraft: "`POST /apps/{appId}/publish -> 200`", "**Output:** `app` (App, required)".
- line 105-109 DeleteApp: "`DELETE /apps/{appId} -> 200`", "**Output:** `appId` ..., `status` (AppStatus, one of: ACTIVE | DELETED, required), `arn` ...".

Smithy operation docs (smithy_query):
- CreateApp: "Creates an app. AWS App Monetization assigns a unique app identifier. This operation is idempotent: a repeated request with the same clientToken returns the app created by the original request."
- CreatePlan: "The plan's identifier is not supplied in the request; AWS App Monetization mints a server-generated planId and returns it on the created plan. The new plan exists on the draft (DRAFT) offering until it is published with PublishDraft."
- PublishDraft: "Publishes the app's current draft configuration to live in a single atomic operation. The published configuration includes all plans, metrics, capabilities, usage packs, add-ons, and free trials."
- DeleteApp: "Deletes an app. If the app's published offering still has plans or metrics, the request fails with a `ConflictException`. Deleting an app that no longer exists returns a `ResourceNotFoundException`."
- Plan.planId doc: "The identifier of the plan. AWS App Monetization generates this value when the plan is created. It is unique within the app and is never reused. Treat it as opaque."
- Plan.stage doc: "The offering stage the plan was read from."

No integration test exercises this workflow yet; the only test is the scaffold example `tests/all/state_roundtrip.rs` (README.md:20-22).

## Steps to Reproduce

1. Start the emulator and point an AppMonetization (restJson1, sigv4 name `appmonetization`) client at it.
2. CreateApp {name: "demo-app", description: "bootstrap demo", clientToken: "tok-1"} -> expect 200 with app.appId minted, app.status=ACTIVE, app.createdAt set, app.arn set. Today: HTTP 501 NotImplemented.
3. Repeat the identical CreateApp with clientToken "tok-1" -> expect the SAME app.appId back (idempotent replay), not a second app.
4. GetApp {appId} -> expect 200 with the stored app: same appId/name/description/status/createdAt/arn as step 2.
5. CreatePlan {appId, definition: {name: "Pro", billingCycle: MONTHLY, subscriptionPrice: {...}}} -> expect 200 with a server-generated plan.planId matching ^[a-z0-9-]+$ and the definition echoed from storage, stage=DRAFT.
6. ListPlans {appId, stage: DRAFT} -> expect the new planId present. ListPlans {appId, stage: PUBLISHED} -> expect it ABSENT.
7. ListPlans {appId, stage: DRAFT, maxResults: 1} after creating two plans -> expect one plan plus a nextToken; re-call with that nextToken -> expect the second plan and no repeat of the first.
8. PublishDraft {appId} -> expect 200; then ListPlans {appId, stage: PUBLISHED} contains the planId and GetPlan reports stage=PUBLISHED.
9. DeleteApp {appId} while the published offering still holds that plan -> expect ConflictException (HTTP 409).
10. ArchivePlan/empty the published offering (or archive the plan) then DeleteApp {appId} -> expect 200 with status=DELETED; GetApp {appId} -> expect ResourceNotFoundException (HTTP 404); DeleteApp {appId} again -> expect ResourceNotFoundException.
