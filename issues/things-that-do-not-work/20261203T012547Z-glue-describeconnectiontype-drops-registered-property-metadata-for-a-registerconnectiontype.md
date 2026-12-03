Issue-Source: trace-sweep-divergence
Issue-Trace: glue-connection-type-registration-lifecycle
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: glue-connection-type-registration-lifecycle
Issue-Shape-Id: com.amazonaws.glue#AWSGlue
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.AuthenticationConfiguration.AuthenticationType.AllowedValues[*].DisplayName
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.AuthenticationConfiguration.AuthenticationType.DataType
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.AuthenticationConfiguration.AuthenticationType.DisplayName
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.AuthenticationConfiguration.AuthenticationType.Phase
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.AuthenticationConfiguration.BasicAuthenticationProperties.PASSWORD
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.AuthenticationConfiguration.BasicAuthenticationProperties.USERNAME
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.AuthenticationConfiguration.SecretArn.DataType
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.AuthenticationConfiguration.SecretArn.Description
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.AuthenticationConfiguration.SecretArn.DisplayName
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.AuthenticationConfiguration.SecretArn.Phase
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.AuthenticationConfiguration.SecretArn.Validations[*]
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.Capabilities.SupportsCatalogFederation
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.Capabilities.SupportsCustomHttpProxy
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.Capabilities.SupportsResourceRetrieval
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.Capabilities.SupportsServiceManagedAuthorization
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.ConnectionOptions.ENTITY_NAME.DataOperationScopes
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.ConnectionOptions.ENTITY_NAME.DataType
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.ConnectionOptions.ENTITY_NAME.Description
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.ConnectionOptions.ENTITY_NAME.DisplayName
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.ConnectionProperties.ROLE_ARN
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.ConnectionProperties.URL.DataType
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.ConnectionProperties.URL.Description
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.ConnectionProperties.URL.DisplayName
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.ConnectionProperties.URL.Phase
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.ConnectionProperties.URL.Validations[*]
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.ConnectorAuthenticationConfiguration
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.PhysicalConnectionRequirements.AvailabilityZone.DataType
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.PhysicalConnectionRequirements.AvailabilityZone.Description
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.PhysicalConnectionRequirements.AvailabilityZone.DisplayName
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.PhysicalConnectionRequirements.SecurityGroupIdList.DataType
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.PhysicalConnectionRequirements.SecurityGroupIdList.Description
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.PhysicalConnectionRequirements.SecurityGroupIdList.DisplayName
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.PhysicalConnectionRequirements.SubnetId.DataType
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.PhysicalConnectionRequirements.SubnetId.Description
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.PhysicalConnectionRequirements.SubnetId.DisplayName
Issue-Key: glue|DescribeConnectionType|2xx->2xx|$.RestConfiguration.__type
Issue-Related: 20261201T225959Z-glue-describeconnectiontype-and-getplan-response-bodies-are-emulator-authored.md
Issue-Commit: 905bda787769d4b659bc3e755a2f0a49bb09f5a0

# DescribeConnectionType drops registered Property metadata for a RegisterConnectionType-created type

> _Note: this issue was identified against the code base at commit `905bda787769d4b659bc3e755a2f0a49bb09f5a0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeConnectionType

## Description
One net-new cause in glue. The emulator answers DescribeConnectionType with 200 but serves a skeletal descriptor for a connection type that was just created by RegisterConnectionType: the property metadata that was registered is not re-serialized, including members the Smithy model marks @required.

Cause 1 of 1: DescribeConnectionType on a type created by RegisterConnectionType omits the registered Property/Capabilities/RestConfiguration metadata.
AWS: Smithy com.amazonaws.glue#DescribeConnectionType output shape DescribeConnectionTypeResponse binds ConnectionType, Description, Capabilities (glue#Capabilities), ConnectionProperties, ConnectionOptions, AuthenticationConfiguration (glue#AuthConfiguration), ComputeEnvironmentConfigurations, PhysicalConnectionRequirements, AthenaConnectionProperties, PythonConnectionProperties, SparkConnectionProperties and RestConfiguration; ConnectionProperties / ConnectionOptions / PhysicalConnectionRequirements are PropertiesMap, i.e. maps of glue#Property. Smithy glue#Property marks Name, Description, Required and PropertyTypes @required and also carries DefaultValue, AllowedValues, DataOperationScopes, KeyOverride and PropertyLocation. Smithy glue#AuthConfiguration marks AuthenticationType (a Property) @required and carries SecretArn, OAuth2Properties, BasicAuthenticationProperties and CustomAuthenticationProperties. Smithy glue#Capabilities marks SupportedAuthenticationTypes, SupportedDataOperations and SupportedComputeEnvironments @required. Smithy glue#RestConfiguration binds GlobalSourceConfiguration, ValidationEndpointConfiguration and EntityConfigurations. The model does not name Categories, DisplayName, LogoUrl, ConnectorAuthenticationConfiguration, the Capabilities Supports* booleans, the Property members DataType / DisplayName / Phase / PropertyType / Validations, or the awsJson1.1 __type discriminator, so for those this is recorded behavior only: the recording shows AWS echoing the full registered descriptor — every Property object populated (Name, Description, DisplayName, DataType, Phase, PropertyType/PropertyTypes, Required, Validations, plus KeyOverride and PropertyLocation for secret members), the Capabilities Supports* flags, Categories, DisplayName, LogoUrl, ConnectorAuthenticationConfiguration, and a __type member on each nested structure.
Emulator: the 200 body is a subset of that descriptor. AuthenticationConfiguration loses its __type, its AuthenticationType sub-members (DataType, DisplayName, Phase, Validations and AllowedValues[0].DisplayName) and both BasicAuthenticationProperties entries (USERNAME, PASSWORD), and its SecretArn keeps only an emulator-written Description while losing DataType, DisplayName, Phase and its REGEX Validations entry. Capabilities loses SupportsCatalogFederation, SupportsCustomHttpProxy, SupportsResourceRetrieval, SupportsServiceManagedAuthorization and __type. ConnectionOptions.ENTITY_NAME and ConnectionProperties.URL lose Name and Description (both @required on glue#Property) along with DataType, DisplayName, Phase, Validations and DataOperationScopes; ConnectionProperties.ROLE_ARN is absent entirely. Categories, DisplayName, LogoUrl, ConnectorAuthenticationConfiguration, every PhysicalConnectionRequirements property (AvailabilityZone, SecurityGroupIdList, SubnetId) and RestConfiguration.__type are absent. The one text member it does serve is reworded: where AWS returns the fixed SecretArn description 'Choose a secret from AWS Secrets Manager. AWS secrets eliminate hardcoding sensitive information.' the emulator returns its own sentence "The ARN of the Secrets Manager secret holding this connection's credentials." — that description string is fixed text for this member and carries no request- or state-derived values, so it must match exactly.
Why: register-then-describe is the round trip a caller uses to confirm what it registered and to learn which properties a connection of that type needs before CreateConnection. Because the describe response discards the registered property metadata, the registration looks like it lost data, a console or SDK caller has nothing to render or validate a CreateConnection payload against, and the absence of @required Property.Name / Property.Description / Property.PropertyTypes and of the Capabilities Supports* flags makes the document fail or silently default in a strict SDK deserializer.
Fix: the DescribeConnectionType handler and its serializer in the glue service crate, together with the state RegisterConnectionType persists — the registered Property, Capabilities and RestConfiguration metadata must be stored in full and re-serialized in full (including the nested Property members and the awsJson1.1 __type discriminators) instead of being projected down to a handful of members.
Traces: glue-connection-type-registration-lifecycle#task#2 (DescribeConnectionType, 200 vs 200, ~40 diverging keys under $.AuthenticationConfiguration, $.Capabilities, $.ConnectionOptions, $.ConnectionProperties, $.PhysicalConnectionRequirements, $.RestConfiguration plus $.Categories, $.DisplayName, $.LogoUrl, $.ConnectorAuthenticationConfiguration).

Related open issue that does NOT cover this cluster: 20261201T225959Z-glue-describeconnectiontype-and-getplan-response-bodies-are-emulator-authored.md discusses this same step in its prose, but its replay pointer (Issue-Trace-Ids) names the fixture 'glue-connection-type-registration-lifecycle' with no step, so this divergence cluster is not bound to it and the replay sweep reports it unowned — a fix closed against that issue would never re-run this step. 20261128T224517Z-glue-describeconnectiontype-absent-type-refusal-message-is-emulator.md covers only DescribeConnectionType's absent-type 400 message, and 20261130T033634Z-glue-3-net-new-causes-read-responses-carry.md covers ListConnectionTypes' catalog rows, not the registered-type descriptor.

## Evidence
Fixture glue-connection-type-registration-lifecycle, step task#2, operation DescribeConnectionType, expected status 200 / actual status 200, verdict mismatch.

Missing in actual (got None) where the recording has a value:
- $.AuthenticationConfiguration.AuthenticationType.AllowedValues[0].DisplayName (expected 'BASIC')
- $.AuthenticationConfiguration.AuthenticationType.DataType (expected 'STRING')
- $.AuthenticationConfiguration.AuthenticationType.DisplayName (expected 'Authentication Type')
- $.AuthenticationConfiguration.AuthenticationType.Phase (expected 'CONNECTION_CREATION')
- $.AuthenticationConfiguration.BasicAuthenticationProperties.USERNAME (expected a Property: DataType 'STRING', DisplayName 'Username', KeyOverride 'username', Name 'USERNAME', Phase 'CONNECTION_CREATION', PropertyLocation 'HEADER', PropertyType 'SECRET', Required true, Validations [])
- $.AuthenticationConfiguration.BasicAuthenticationProperties.PASSWORD (expected the same Property shape with Name 'PASSWORD', DisplayName 'Password', KeyOverride 'password')
- $.AuthenticationConfiguration.SecretArn.DataType (expected 'STRING'), .DisplayName (expected 'AWS Secret'), .Phase (expected 'CONNECTION_CREATION'), .Validations[0] (expected {ValidationType 'REGEX', Description 'Entry must be in IAM ARN format', Patterns [the secretsmanager ARN pattern]})
- $.Capabilities.SupportsCatalogFederation, .SupportsCustomHttpProxy, .SupportsResourceRetrieval, .SupportsServiceManagedAuthorization (expected false)
- $.Categories, $.DisplayName, $.LogoUrl, $.ConnectorAuthenticationConfiguration
- $.ConnectionOptions.ENTITY_NAME.{DataOperationScopes, DataType, Description, DisplayName}
- $.ConnectionProperties.ROLE_ARN (whole Property)
- $.ConnectionProperties.URL.{DataType, Description, DisplayName, Phase, Validations[0]}
- $.PhysicalConnectionRequirements.AvailabilityZone.{DataType, Description, DisplayName}; .SecurityGroupIdList.{DataType, Description, DisplayName}; .SubnetId.{DataType, Description, DisplayName}
- $.RestConfiguration.__type

Value mismatch:
- $.AuthenticationConfiguration.SecretArn.Description: expected 'Choose a secret from AWS Secrets Manager. AWS secrets eliminate hardcoding sensitive information.', got "The ARN of the Secrets Manager secret holding this connection's credentials." (fixed text for this member; no variable parts).

Smithy grounding: glue#Property.Name, .Description, .Required and .PropertyTypes are @required; glue#AuthConfiguration.AuthenticationType is @required; glue#Capabilities' three Supported* lists are @required; DescribeConnectionTypeResponse binds ConnectionProperties / ConnectionOptions / PhysicalConnectionRequirements as PropertiesMap (map of Property) and binds RestConfiguration. The connection-type name, the account id and the registered URL/role values in this recording come from the fixture's own request and are not part of the requirement; the member set, the @required Property fields, the Supports* flags and the SecretArn description text are.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture glue-connection-type-registration-lifecycle and compare step task#2.
3. The fixture calls RegisterConnectionType for a REST- prefixed custom connection type carrying authentication, connection-property, connection-option and physical-connection-requirement metadata, then calls DescribeConnectionType for that same type.
4. Diff the 200 response body against the recording: AuthenticationConfiguration loses its AuthenticationType sub-members, BasicAuthenticationProperties and the SecretArn metadata; Capabilities loses all four Supports* booleans; ConnectionOptions.ENTITY_NAME and ConnectionProperties.URL lose the @required Name/Description plus DataType/DisplayName/Phase/Validations; ConnectionProperties.ROLE_ARN, Categories, DisplayName, LogoUrl, ConnectorAuthenticationConfiguration, all three PhysicalConnectionRequirements properties and RestConfiguration.__type are absent; and SecretArn.Description is the emulator's own sentence rather than AWS's fixed text.
