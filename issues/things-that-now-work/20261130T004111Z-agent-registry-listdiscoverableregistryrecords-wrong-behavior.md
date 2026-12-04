Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: b5e1d5eea51119ae50d3264353b0c05ff5481d1c

# The signatureAgentCard descriptor is dropped from every discovery projection on the false premise that the owning plane declares no such member

_Filed: 2026-11-30T00:41:10Z_
_Operation: ListDiscoverableRegistryRecords | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `b5e1d5eea51119ae50d3264353b0c05ff5481d1c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate projects a control-plane record into the discovery shapes member by member (`src/state/owner.rs::descriptors`). Six descriptor entries are copied; the seventh, `signatureAgentCard`, is hardcoded to `None` with a comment asserting that the owner's `Descriptors` declares no member for it. That premise is false: the control-plane crate this file imports as `owner` declares `pub signature_agent_card: Option<SignatureAgentCardDescriptor>` on the very `com.amazonaws.agentregistrycontrol#Descriptors` struct, and `CreateRegistryRecord` stores the request's whole `Descriptors` value, so a web-bot record really can hold one.

Three consequences, all in this crate:

1. `DiscoverableRegistryRecordSummary$descriptorTypes` (the List answer) can never contain `signatureAgentCard`, although `descriptor_types()` derives the key list from `DESCRIPTOR_TYPE_KEYS`, which includes it.
2. `ListDiscoverableRegistryRecords` ACCEPTS `filters:[{name:"descriptorType",values:["signatureAgentCard"]}]` — `admissible_values` returns `&crate::state::DESCRIPTOR_TYPE_KEYS` — yet the filter can never match any record, so a well-formed, accepted filter is guaranteed to answer an empty page. The crate's own state module says that one list is "both what a record's own key list is drawn from ([`descriptor_types`]) and the set of values a `descriptorType` filter may name", so one half of that sentence is unreachable by construction.
3. `RegistryRecordSummary$descriptors` (BatchGet / Search) silently omits a descriptor entry the owning store holds, i.e. stored content is lost on the read path rather than reported.

The fix is the same member-by-member copy its six siblings already get (the discovery crate even has the target shape: `src/ops/types/shared_types.rs:127` `SignatureAgentCardDescriptor`), so this is not a new feature — it is one branch of an existing projection wired to a constant `None`.

## Evidence

Smithy, `Descriptors$signatureAgentCard` (smithy_query query="shape" shape="Descriptors"):
  "The signature agent card descriptor, populated when the record represents a web bot. It identifies the JSON Web Key Set (JWKS) used to verify the bot's HTTP message signatures."
Smithy, `DiscoverableRegistryRecordSummary$descriptorTypes`:
  "The descriptor types that are present on this registry record. Each value corresponds to a descriptor entry key on the approved record."

The false premise — services/service-com-amazonaws-agentregistry-agentregistry/src/state/owner.rs:250-257:
  "// The discovery surface publishes a seventh descriptor entry, the signature agent
   // card of a web bot, that the owner's `Descriptors` declares no member for
   // (`owner::Descriptors` carries six: mcpServer, a2aAgentCard,
   // agentSkillsDefinition, custom, http, agui). A record therefore never carries
   // one, and the entry is absent rather than invented ...
   signature_agent_card: None,"
where `owner` is bound at owner.rs:27:
  "use ::service_com_amazonaws_agentregistrycontrol_agentregistrycontrol::ops::types as owner;"

The refutation — services/service-com-amazonaws-agentregistrycontrol-agentregistrycontrol/src/ops/types/shared_types.rs:79-89:
  "#[smithy_macros::smithy(shape = \"com.amazonaws.agentregistrycontrol#Descriptors\")]
   pub struct Descriptors {
       pub mcp_server: ... ,
       ...
       pub signature_agent_card: Option<SignatureAgentCardDescriptor>,
   }"
and the owner stores whatever the request supplied — create_registry_record_types.rs:22 "pub descriptors: Descriptors," with create_registry_record.rs:459 "descriptors: Some(input.descriptors),".

The inconsistency inside THIS crate — src/state.rs:55-71:
  "/// The keys are that structure's member names ... so this is both what a record's own
   /// key list is drawn from ([`descriptor_types`]) and the set of values a
   /// `descriptorType` filter may name.
   pub const DESCRIPTOR_TYPE_KEYS: [&str; 7] = [ ... \"signatureAgentCard\", ];"
and src/ops/list_discoverable_registry_records.rs:350-357:
  "FILTER_DESCRIPTOR_TYPE => &crate::state::DESCRIPTOR_TYPE_KEYS,"
with the match at :371-375 testing `record.descriptor_types()`, which can never carry that key because owner.rs:257 forces the member to `None`.

Test coverage: tests/all/discovery_read_path.rs:2415-2419 states the reason this is pinned — "a record's skill package ... and its signature agent card (the seventh descriptor entry key) are content the control plane is given for a record, and its model declares neither" — the same false premise; the assertion itself (:2455-2458) only requires absence for records that carry no signature card, which stays true after the projection is wired up, since no seeded record carries one.

## Steps to Reproduce

1. Through AgentRegistryControl: CreateRegistry(name=<unique>, approvalConfiguration={"autoApprovalRules":["APPROVE_ALL"]}) and wait for READY.
2. CreateRegistryRecord(registryId=..., name=<unique>, recordType="WEB_BOT", descriptors={"signatureAgentCard": {...}}) and SubmitRegistryRecordForApproval so the record becomes APPROVED and discoverable.
3. Call ListDiscoverableRegistryRecords(registryId=...). Expected: the record's `descriptorTypes` contains "signatureAgentCard". Observed: the key is absent, because src/state/owner.rs:257 projected the descriptor as None.
4. Call ListDiscoverableRegistryRecords(registryId=..., filters=[{"name":"descriptorType","values":["signatureAgentCard"]}]). The filter value is accepted (it is in DESCRIPTOR_TYPE_KEYS) but the page is always empty.
5. Call BatchGetDiscoverableRegistryRecord(entries=[{registryId:..., recordIds:[<recordId>]}]). Expected: `descriptors.signatureAgentCard` as stored. Observed: the member is absent, while the owner's store still holds it (GetRegistryRecord on the control plane reports it).
