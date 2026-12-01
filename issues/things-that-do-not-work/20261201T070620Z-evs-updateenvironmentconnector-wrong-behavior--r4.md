Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: ddbf8eedb55b141b4bb10666e68faea29f8a5fde

# A connector's credential secret is compared as the spelling the request used, so naming the stored secret by its other form restarts the connector (and refuses the sibling create's idempotent repeat)

_Filed: 2026-12-01T07:06:20Z_
_Operation: UpdateEnvironmentConnector | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `ddbf8eedb55b141b4bb10666e68faea29f8a5fde`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`secretIdentifier` is "The ARN or name of" one Secrets Manager secret, and this crate resolves it to a string before comparing: an identifier that already is an ARN is kept verbatim, while a bare NAME becomes the PARTIAL-ARN form `arn:aws:secretsmanager:<region>:<account>:secret:<name>`. A secret therefore has TWO spellings that `resolve_secret_arn` maps to two DIFFERENT strings — the full ARN Secrets Manager minted (`...:secret:evs/vcf-AbCd12`) and the partial ARN built from its name (`...:secret:evs/vcf`) — even though both name the SAME secret, which is exactly what the same handler relies on one line earlier when it validates the credentials through Secrets Manager's own store accessor.

`UpdateEnvironmentConnector` decides "does this call reconfigure anything?" by comparing those two strings (`connector.secret_arn != secret_arn`). So a request that names the secret the connector already points at, spelled in its other accepted form, is treated as a reconfiguration: the connector is moved to `UPDATING`, its `modifiedAt` is re-stamped, the environment is re-stamped through `note_child_change`, the environment health checks are recomputed, and `Connector$secretArn` is rewritten to a second string for one and the same secret. The handler's own comment, directly above that comparison, states the opposite rule — and the comparison beside it, for `applianceFqdn`, really is semantic (`same_dns_name`), so the two halves of the same `match` disagree about whether "already carries" means the value or its spelling.

Same root cause, second symptom, in the sibling create: `CreateEnvironmentConnector`'s `@idempotent` repeat requires `existing.secret_arn == secret_arn`, so a repeat naming the same appliance and the same secret in its other form falls through to the type conflict and is answered `ValidationException` ("only one connector of each type can be created per environment") instead of the stored record the comment promises. (Filed here rather than as a second issue, because the fix is one: resolve the identifier to the secret it NAMES before deciding identity, as the credential check already does.)

Fixing this changes no response for any form pair already covered by the suites: a name and the partial ARN of that name resolve to one secret today and would keep doing so.

## Evidence

The rule the handler states, `services/service-com-amazonaws-evs-amazonelasticvmwareservice/src/ops/update_environment_connector.rs:307-313`:
```
        // The reconfiguration itself. A value the connector already carries is NOT a
        // change: the record keeps its state and its modifiedAt, so repeating the call
        // neither restarts the connector nor moves a stamp. "Already carries" is decided
        // by what the value NAMES, not by how the request spelled it — an appliance FQDN
        // is a domain name and a secret identifier an ARN or a name of one secret — so a
        // request naming the stored appliance or the stored secret in its other form
        // reconfigures nothing and the stored record is left exactly as it was.
```
The code under it. The FQDN half compares what the value NAMES — `update_environment_connector.rs:316-317`:
```
                let changed =
                    !crate::state::same_dns_name(&connector.appliance_fqdn, appliance_fqdn);
```
while the secret half compares the SPELLING's resolved string — `update_environment_connector.rs:333`:
```
                let changed = connector.secret_arn != secret_arn;
```
and a `changed` of `true` restarts the connector, `update_environment_connector.rs:376-392`:
```
            let pending =
                crate::state::PendingConnectorState::starting_now(crate::state::CONNECTOR_ACTIVE);
            connector.state = crate::state::CONNECTOR_UPDATING.to_string();
            connector.modified_at_ms = modified_at_ms;
...
            environment.note_child_change(modified_at_ms);
```

That the two spellings of ONE secret resolve to two different strings is this crate's own statement — `src/state/secret_resources.rs:14-21`:
```
//! An identifier that already is an ARN names the secret the caller meant and is reported
//! unchanged — rewriting it would report a different secret. A NAME is resolved the way
//! every other ARN of this emulator is built, ... :
//! `arn:aws:secretsmanager:<region>:<account>:secret:<name>`. That is the PARTIAL-ARN form
//! of a secret — the ARN without the hyphen and six random characters Secrets Manager
//! appends when it creates one — which is a form Secrets Manager itself accepts as a
//! `SecretId`, so the value a connector reports is an ARN the caller can use directly.
```
implemented at `src/state/secret_resources.rs:71-80`:
```
pub fn resolve_secret_arn(region: &str, secret_identifier: &str) -> String {
    if is_arn_form(secret_identifier) {
        return secret_identifier.to_string();
    }
    ::engine::emulator_arn(
        "secretsmanager",
        region,
        &format!("secret:{secret_identifier}"),
    )
}
```
And the SAME request's credential check treats both spellings as one secret — `src/state/secret_resources.rs:223-228`:
```
    let Some(secret) = store
        .get(secret_region(region, secret_identifier), secret_identifier)
        .filter(|secret| !secret.scheduled_for_deletion())
```
because that accessor resolves name, full ARN and partial ARN alike (`services/service-com-amazonaws-secretsmanager-secretsmanager/src/state.rs:3631-3653`):
```
    /// The secret a `SecretId` names in `region`: the bare secret name, the full
    /// ARN, or the partial ARN (the ARN without the trailing hyphen and six
    /// random characters, which a caller that never saw the full ARN can still
    /// build).
    pub fn resolve(&self, region: &str, secret_id: &str) -> Option<SecretKey> {
```
So one call validates the credentials of the secret the identifier names, and then declares that same secret to be a different one.

The sibling create's identical comparison — `src/ops/create_environment_connector.rs:311-323`:
```
            // The stored record is the one this request asks for when it names the same
            // appliance and the same secret — what each value NAMES, not how the request
            // spelled it: ...
            if existing.is_live()
                && crate::state::same_dns_name(&existing.appliance_fqdn, &input.appliance_fqdn)
                && existing.secret_arn == secret_arn
            {
                return Ok(CreateEnvironmentConnectorOutput {
                    connector: Some(existing.to_wire(&environment_id)),
                });
            }
```

Test coverage: `tests/all/connector_secret_arn.rs:236-262` covers only the name/ARN-of-that-name pair as "not a change" (rows "an update naming the stored secret by the ARN of its name" and "... by its bare name again", both `false`), and every `true` row names a genuinely DIFFERENT secret (`EVERY_CHARACTER_NAME`, `FULL_ARN` = `...:secret:evs/vcf-AbCd12`, `SHORTEST_NAME`). The full-ARN-versus-name pair OF ONE SECRET is pinned by no row — and the suite's own fixture builds exactly such a secret: `tests/all/environment_lifecycle.rs:357-361` registers it with `name = secret_name_in(identifier)` (`evs/vcf`) and `arn = secret_arn_of(identifier)` (`...:secret:evs/vcf-AbCd12`).

## Steps to Reproduce

1. Register a credential secret the way the suites do (tests/all/environment_lifecycle.rs:340-383) for the identifier `arn:aws:secretsmanager:us-west-2:000000000000:secret:evs/vcf-AbCd12` — a secret whose NAME is `evs/vcf` and whose full ARN carries the six-character suffix — storing `username` and `password`.
2. CreateEnvironment and let it settle to CREATED.
3. CreateEnvironmentConnector with `type` VCENTER, some `applianceFqdn`, and `secretIdentifier` = `arn:aws:secretsmanager:us-west-2:000000000000:secret:evs/vcf-AbCd12`; poll until the connector is ACTIVE. Note `secretArn` and `modifiedAt`.
4. Call UpdateEnvironmentConnector with `secretIdentifier` = `evs/vcf` — the bare NAME of that SAME secret, the other form the member accepts and the form `credential_secret_failures` resolves to that very secret. Observed: 200 with `state` `UPDATING`, a moved `modifiedAt`, the environment re-stamped, and `secretArn` rewritten to `arn:aws:secretsmanager:us-west-2:000000000000:secret:evs/vcf`. Expected per update_environment_connector.rs:307-313: nothing changes and the stored record is returned as it was.
5. Call CreateEnvironmentConnector again with the same `type`, the same `applianceFqdn` and `secretIdentifier` = `evs/vcf`: the idempotent repeat is refused with ValidationException naming `type` ("only one connector of each type can be created per environment") instead of reporting the stored connector.
