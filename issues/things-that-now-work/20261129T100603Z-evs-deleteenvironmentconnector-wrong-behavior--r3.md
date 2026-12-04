Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 58cf08315543d23e87618bc44eae57466e08d147

# A non-vCenter connector sharing an applianceFqdn with the vCenter connector cannot be deleted: the entitlement gate ignores connector type

_Filed: 2026-11-29T10:06:03Z_
_Operation: DeleteEnvironmentConnector | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `58cf08315543d23e87618bc44eae57466e08d147`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DeleteEnvironmentConnector` refuses a delete while "the connector's vCenter still has N entitlement(s)". The count comes from `StoredEnvironment::entitlements_sharing_vcenter`, which decides "the same vCenter" from the `applianceFqdn` ALONE: it collects every connector of the environment whose `applianceFqdn` is the same DNS name as the addressed connector's, whatever `ConnectorType` each of them is, and counts the live entitlements of that set.

But this crate single-homes the rule that an entitlement exists only through a VCENTER connector: `CreateEntitlement` refuses any other type, and `CONNECTOR_TYPE_VCENTER` is documented as "the type of connector an entitlement is created through". So a connector whose type is `SDDC_MANAGER` or `OPERATIONS_MANAGER` targets no vCenter at all and can hold no entitlement — yet if it happens to carry the same `applianceFqdn` as the environment's VCENTER connector, its deletion is refused with HTTP 400 and a message blaming entitlements that are not associated with it, and nothing can ever delete it until the vCenter's entitlements are removed.

Two connectors of one environment CAN share an `applianceFqdn`: `CreateEnvironmentConnector`'s only uniqueness rule is "only one connector of each type can be created per environment", and the FQDN is compared there only against a connector of the SAME type, so a VCENTER@vc.example.com and an SDDC_MANAGER@vc.example.com are both admitted.

## Evidence

The modelled rule, which scopes the precondition to the vCenter — `smithy_query(query="doc", shape="DeleteEnvironmentConnector")`:
```
<p>Deletes a connector from an Amazon EVS environment.</p> <note> <p>Before deleting a connector, you must remove all entitlements that are associated with the same vCenter.</p> </note>
```

The gate, which filters on `applianceFqdn` and NOT on `ConnectorType` — services/service-com-amazonaws-evs-amazonelasticvmwareservice/src/state.rs:2208-2221:
```
    pub fn entitlements_sharing_vcenter(&self, connector_id: &str) -> usize {
        let Some(connector) = self.connectors.get(connector_id) else {
            return 0;
        };
        let same_vcenter: BTreeSet<&str> = self
            .connectors
            .values()
            .filter(|other| same_dns_name(&other.appliance_fqdn, &connector.appliance_fqdn))
            .map(|other| other.connector_id.as_str())
            .collect();
        self.live_entitlements()
            .filter(|entitlement| same_vcenter.contains(entitlement.connector_id.as_str()))
            .count()
    }
```

The same crate's rule that only a VCENTER connector can carry an entitlement — src/ops/create_entitlement.rs:242-250:
```
        if crate::state::live_connector(environment, &input.connector_id)
            .filter(|connector| connector.connector_type == crate::state::CONNECTOR_TYPE_VCENTER)
            .is_none()
        {
            return Err(CreateEntitlementErrorModeled::ResourceNotFoundException(
                crate::state::connector_not_found(&input.connector_id),
            )
            .into());
        }
```
and src/state.rs:236-241:
```
/// Windows Server license-included IS the entitlement surface (`EntitlementType` has
/// the single value `WINDOWS_SERVER`), so it is the type of connector an entitlement is
/// created through: "using the provided vCenter Server connector" (`CreateEntitlement`
/// doc).
pub const CONNECTOR_TYPE_VCENTER: &str = "VCENTER";
```

What the handler does with the count — src/ops/delete_environment_connector.rs:248 and :274-293:
```
        let blocking_entitlements = environment.entitlements_sharing_vcenter(&input.connector_id);
...
        if !already_going_away && blocking_entitlements > 0 {
...
                        "connectorId",
                        &format!(
                            "names a connector whose vCenter still has \
                             {blocking_entitlements} entitlement(s); all entitlements that are \
                             associated with the same vCenter must be removed with \
                             DeleteEntitlement before the connector is deleted"
```

Why two types can share one FQDN — src/ops/create_environment_connector.rs:300-319 compares the FQDN only against a connector of the SAME type:
```
        // "You can create only one connector of each type per environment": the type is
        // the identity of a connector within its environment, ...
        if let Some(existing) = crate::state::live_connector_of_type(environment, &input.r#type) {
...
            if existing.is_live()
                && crate::state::same_dns_name(&existing.appliance_fqdn, &input.appliance_fqdn)
```

Test coverage: tests/all/connector_deletion.rs:626-646 pins only the complement — an `OPERATIONS_MANAGER` connector for a DIFFERENT appliance is deletable ("A connector for ANOTHER appliance is not in the way of those entitlements, so it is deleted while the replacement above is refused: the rule is about the vCenter."). tests/all/connector_deletion.rs:554-624 pins the VCENTER→VCENTER replacement case. No test creates two connectors of DIFFERENT types with one `applianceFqdn`: tests/all/entitlement_connector.rs:66-69 derives each connector's FQDN from its type (`format!("{}.evs.example.com", connector_type.to_lowercase().replace('_', "-"))`), so the cross-type collision is unexercised.

## Steps to Reproduce

1. CreateEnvironment and let it settle to CREATED.
2. CreateEnvironmentConnector with type=VCENTER, applianceFqdn="vc.example.com", a secret storing username/password.
3. CreateEntitlement on that VCENTER connector for vmIds=["vm-1"] — it is stored and tracks usage.
4. CreateEnvironmentConnector with type=SDDC_MANAGER, applianceFqdn="vc.example.com" (the same appliance name) and a secret storing apiKey — accepted, because the one-per-type rule does not look at the FQDN across types.
5. DeleteEnvironmentConnector for the SDDC_MANAGER connector.
6. Observed: HTTP 400 ValidationException, "names a connector whose vCenter still has 1 entitlement(s); all entitlements that are associated with the same vCenter must be removed with DeleteEntitlement before the connector is deleted", and the connector stays in its state. The SDDC_MANAGER connector is not a vCenter and holds no entitlement — `CreateEntitlement` would have refused it with ResourceNotFoundException — so no entitlement is "associated with the same vCenter" as it, and the delete should be accepted. The only way to delete it is to delete entitlements of a different connector.
