// SPDX-License-Identifier: CC0-1.0

//! What an `AWS::Serverless::GraphQLApi` BECOMES: the AWS AppSync estate the transform
//! expands one declaration into.
//!
//! ## The rule this module implements
//!
//! A SAM declaration is shorthand for the resources the macro writes out, and CloudFormation
//! plans and deploys that OUTPUT: nothing of the Serverless namespace reaches a resource
//! provider. So a GraphQL API declared this way is the `AWS::AppSync::GraphQLApi` the
//! expansion produces, with the schema, the keys, the data sources, the pipeline functions,
//! the resolvers and the cache the declaration states around it — each one a resource of the
//! processed template, created in AWS AppSync itself by that type's own provisioner
//! ([`crate::state::provisioning::appsync_resources`]). A declaration left unexpanded would
//! publish an API nothing serves: its `Fn::GetAtt` values would resolve to nothing and no
//! `GetGraphqlApi` would answer for it, which is what this module exists to avoid.
//!
//! ## The logical ids
//!
//! The API keeps the declaration's OWN logical id, so every `Ref` and `Fn::GetAtt` the
//! template writes against it reads the API's own return values unchanged — the API is what
//! the declaration stands for. Each resource the expansion adds beside it is named for the
//! declaration and the key the property states it under, which is what makes one declaration's
//! children distinct from another's: the schema is `<id>Schema`, a cache `<id>ApiCache`, and a
//! key, a data source or a function the declaration's id followed by the key it is written
//! under. A resolver is named for the type and the field it resolves (`<id><Type><Field>`),
//! those two being what identifies one on an API.
//!
//! A logical id the template declares ITSELF is never displaced: the expansion hands its
//! additions to the caller's `added` map, which the one merge in [`super::expanded_resources`]
//! inserts only where the template declares nothing under that id.
//!
//! ## The properties
//!
//! Every property is carried onto the member of the AppSync type that holds the same thing,
//! and the names are mostly the same on both sides — `Auth.Type` is the API's
//! `AuthenticationType`, `Auth.UserPool` its `UserPoolConfig`, a resolver's `Caching` its
//! `CachingConfig`, a function's `CodeUri` the Amazon S3 location its `CodeS3Location` names.
//! A property stating an s3 URI is carried as the LOCATION the AppSync member takes — that
//! member is the endpoint itself rather than the `{Bucket, Key}` document other types take, so
//! the reference travels exactly as the declaration spelled it.
//!
//! What a resolver and a function name BY KEY — the data source one runs against, the
//! functions a pipeline runs in order — is carried as an `Fn::GetAtt` of the resource that key
//! became, so CloudFormation creates those first and the resolver names the data source AppSync
//! really made. A key the declaration does not state a resource for is carried as the NAME it
//! spells, which is what a declaration naming a data source of another stack states.
//!
//! ## What is deliberately left to the owning service
//!
//! The expansion creates no IAM role and no log group of its own: a data source states the
//! role it reads its backend with (`ServiceRoleArn`), and an API states the role it writes its
//! logs with (`Logging.CloudWatchLogsRoleArn`). A declaration that states neither is expanded
//! as written and judged by AWS AppSync, which is the authority on what each of its calls
//! requires — rather than created against a role nothing granted.
//!
//! Every other property the type publishes becomes a resource or a member here: the keys, the
//! cache, the custom domain and the mapping onto it, the data sources of each kind the property
//! groups them under, the functions, and the resolvers of each type's fields.

use super::*;

/// The type a SAM GraphQL API is declared as, which this module expands.
pub(super) const GRAPHQL_API: &str = "AWS::Serverless::GraphQLApi";

/// The one property the macro cannot expand a declaration PAST being without: the
/// AUTHORIZATION the API admits requests under, which `CreateGraphqlApi` declares required and
/// the SAM resource reference publishes "Required: Yes" — there being no authorization an
/// expansion could choose on a template's behalf.
pub(super) const AUTH: &str = "Auth";

/// The property naming which authorization the API's own provider is, carried as the API's
/// `AuthenticationType`.
const AUTH_TYPE: &str = "Type";

/// The property carrying the OTHER providers the API admits requests under, each stated the
/// same way the primary one is.
const ADDITIONAL: &str = "Additional";

/// Each provider property of `Auth`, against the member of the AppSync type that carries the
/// same configuration.
const AUTH_PROVIDERS: &[(&str, &str)] = &[
    ("LambdaAuthorizer", "LambdaAuthorizerConfig"),
    ("OpenIDConnect", "OpenIDConnectConfig"),
    ("UserPool", "UserPoolConfig"),
];

/// The properties a declaration and the `AWS::AppSync::GraphQLApi` it becomes spell the same
/// way.
const API_PASSTHROUGH: &[&str] = &[
    "EnvironmentVariables",
    "IntrospectionConfig",
    "Name",
    "OwnerContact",
    "QueryDepthLimit",
    "ResolverCountLimit",
    "XrayEnabled",
];

/// The property carrying the API's logging configuration, against the member the AppSync type
/// carries it in.
const LOGGING: &str = "Logging";
const LOG_CONFIG: &str = "LogConfig";

/// The `FieldLogLevel` an API whose logging is asked for as a plain `true` is configured with:
/// the level that logs everything, which is what that spelling asks for.
const LOG_EVERYTHING: &str = "ALL";

/// The two properties the SCHEMA the API serves may be stated as: the document itself, or the
/// Amazon S3 object holding it.
const SCHEMA_INLINE: &str = "SchemaInline";
const SCHEMA_URI: &str = "SchemaUri";

/// The logical-id suffix the schema resource carries.
const SCHEMA_SUFFIX: &str = "Schema";

/// The logical-id suffix the cache resource carries.
const CACHE_SUFFIX: &str = "ApiCache";

/// The property carrying the API's cache, whose members `AWS::AppSync::ApiCache` spells the
/// same way.
const CACHE: &str = "Cache";

/// The property carrying the API's keys, one per key the declaration writes under it.
const API_KEYS: &str = "ApiKeys";

/// A key's expiry, against the member `AWS::AppSync::ApiKey` carries it in.
const EXPIRES_ON: &str = "ExpiresOn";
const EXPIRES: &str = "Expires";

/// The property carrying the CUSTOM DOMAIN the API is also served at, whose members
/// `AWS::AppSync::DomainName` spells the same way — and the logical-id suffixes the domain and
/// the mapping of this API onto it carry.
const DOMAIN_NAME: &str = "DomainName";
const DOMAIN_SUFFIX: &str = "DomainName";
const DOMAIN_ASSOCIATION_SUFFIX: &str = "ApiAssociation";

/// The property carrying the API's data sources, grouped by the KIND of backend each reads.
const DATA_SOURCES: &str = "DataSources";

/// Each data-source kind a declaration groups its data sources under, against the `Type` the
/// `AWS::AppSync::DataSource` it becomes is created as and the member that type carries the
/// backend's own configuration in (`None` for a kind whose data source has none).
///
/// Source: the `DataSources` property of the SAM resource reference, which groups them under
/// exactly these three.
const DATA_SOURCE_KINDS: &[(&str, &str, Option<&str>)] = &[
    (DYNAMODB_KIND, "AMAZON_DYNAMODB", Some("DynamoDBConfig")),
    ("Lambda", "AWS_LAMBDA", Some("LambdaConfig")),
    ("None", "NONE", None),
];

/// The kind whose data source reads a DynamoDB TABLE, which is the one whose configuration
/// members are read off [`DYNAMODB_CONFIG_MEMBERS`].
const DYNAMODB_KIND: &str = "DynamoDb";

/// The properties of a DynamoDB data source that are its TABLE's configuration, against the
/// members `DynamoDBConfig` carries them in.
const DYNAMODB_CONFIG_MEMBERS: &[(&str, &str)] = &[
    ("TableName", "TableName"),
    ("Region", "AwsRegion"),
    ("UseCallerCredentials", "UseCallerCredentials"),
    ("Versioned", "Versioned"),
    ("DeltaSync", "DeltaSyncConfig"),
];

/// The one property of a Lambda data source that is its FUNCTION's configuration, against the
/// member `LambdaConfig` carries it in.
const LAMBDA_CONFIG_MEMBERS: &[(&str, &str)] = &[("FunctionArn", "LambdaFunctionArn")];

/// The pseudo parameter a DynamoDB data source that states no Region reads its table in: the
/// Region the stack is deployed in, which is where a template that names a table without one
/// means.
const STACK_REGION: &str = "AWS::Region";

/// The property carrying the API's pipeline functions, one per function the declaration writes
/// under it.
const FUNCTIONS: &str = "Functions";

/// The property carrying the API's resolvers, grouped by the type whose fields they resolve.
const RESOLVERS: &str = "Resolvers";

/// The properties a function or a resolver and the AppSync type it becomes spell the same way.
const EXECUTABLE_PASSTHROUGH: &[&str] = &["Description", "MaxBatchSize"];

/// The property naming the runtime a function or a resolver runs on, which both sides spell the
/// same — but whose VERSION member they do not: a declaration states the runtime's `Version`,
/// while `AppSyncRuntime` carries it as the `RuntimeVersion` the owning call requires.
const RUNTIME: &str = "Runtime";
const RUNTIME_VERSION_DECLARED: &str = "Version";
const RUNTIME_VERSION: &str = "RuntimeVersion";

/// The runtime a definition written as CODE runs on: `AppSyncRuntime$name` — "currently, the
/// only allowed value is `APPSYNC_JS`" — and `$runtimeVersion` — "currently, the only allowed
/// version is `1.0.0`". Both members are required of that shape, so a declaration that states
/// code and leaves either unsaid is created with the one value the member admits.
const APPSYNC_JS: &str = "APPSYNC_JS";
const APPSYNC_JS_VERSION: &str = "1.0.0";

/// The property carrying the version of the MAPPING TEMPLATES a function written in VTL runs,
/// and the one value it takes: `CreateFunction$functionVersion` — "currently, the supported
/// value is 2018-05-29 … when using VTL and mapping templates, the functionVersion is
/// required". A function that states no code runs its mapping templates, so it is created with
/// that version.
const FUNCTION_VERSION: &str = "FunctionVersion";
const MAPPING_TEMPLATE_VERSION: &str = "2018-05-29";

/// The property naming the data source a function or a resolver runs against, against the
/// member that names it on the AppSync side.
const DATA_SOURCE: &str = "DataSource";
const DATA_SOURCE_NAME: &str = "DataSourceName";

/// The two properties the CODE a function or a resolver runs may be stated as, against the
/// members the AppSync type carries each in.
const INLINE_CODE: &str = "InlineCode";
const CODE: &str = "Code";
const CODE_URI: &str = "CodeUri";
const CODE_S3_LOCATION: &str = "CodeS3Location";

/// The property naming the functions a PIPELINE resolver runs, in order.
const PIPELINE: &str = "Pipeline";

/// The `ResolverKind` a resolver that runs a pipeline of functions is created as.
const PIPELINE_KIND: &str = "PIPELINE";

/// The property carrying a resolver's caching, and a resolver's and a function's conflict
/// handling, against the members the AppSync types carry them in.
const CACHING: &str = "Caching";
const CACHING_CONFIG: &str = "CachingConfig";
const SYNC: &str = "Sync";
const SYNC_CONFIG: &str = "SyncConfig";

/// The property a resolver names the field it resolves by, where it states one rather than
/// being written under that field's own name.
const FIELD_NAME: &str = "FieldName";

/// The member every child of the API names the API by, and the attribute that id is read off
/// the expanded API as.
const API_ID: &str = "ApiId";

/// Expand one `AWS::Serverless::GraphQLApi` declaration into the AppSync estate it stands for.
///
/// `primary` takes the API itself, under the declaration's own logical id; `added` takes every
/// resource the expansion synthesizes beside it, so a logical id the template declares itself
/// is never displaced.
pub(super) fn expanded(
    primary: &mut Map<String, Value>,
    added: &mut Map<String, Value>,
    logical_id: &str,
    declaration: &Value,
    properties: &Value,
) {
    let condition = declaration.get("Condition");
    primary.insert(
        logical_id.to_string(),
        carried_over(
            declaration,
            crate::state::template::APPSYNC_GRAPHQL_API,
            api_properties(logical_id, properties),
        ),
    );
    let api = api_reference(logical_id);
    if let Some(schema) = schema_properties(properties, &api) {
        added.insert(
            format!("{logical_id}{SCHEMA_SUFFIX}"),
            conditioned(
                resource(crate::state::template::APPSYNC_GRAPHQL_SCHEMA, schema),
                condition,
            ),
        );
    }
    if let Some(cache) = properties.get(CACHE).and_then(Value::as_object) {
        let mut members = cache.clone();
        members.insert(API_ID.to_string(), api.clone());
        added.insert(
            format!("{logical_id}{CACHE_SUFFIX}"),
            conditioned(
                resource(crate::state::template::APPSYNC_API_CACHE, members),
                condition,
            ),
        );
    }
    for (key, declared) in object(properties.get(API_KEYS)) {
        added.insert(
            format!("{logical_id}{}", logical_fragment(&key)),
            conditioned(
                resource(
                    crate::state::template::APPSYNC_API_KEY,
                    api_key_properties(&declared, &api),
                ),
                condition,
            ),
        );
    }
    // The CUSTOM DOMAIN the API is also served at is a resource of its own, and the mapping of
    // this API onto it another: `CreateDomainName` makes the name, `AssociateApi` points it at
    // an API, and a domain with no mapping serves nothing.
    if let Some(domain) = properties.get(DOMAIN_NAME).and_then(Value::as_object) {
        let domain_id = format!("{logical_id}{DOMAIN_SUFFIX}");
        added.insert(
            domain_id.clone(),
            conditioned(
                resource(
                    crate::state::provisioning::appsync_domain_names::APPSYNC_DOMAIN_NAME,
                    domain.clone(),
                ),
                condition,
            ),
        );
        let mut mapping = Map::new();
        mapping.insert(API_ID.to_string(), api.clone());
        if let Some(name) = domain.get(DOMAIN_NAME) {
            mapping.insert(DOMAIN_NAME.to_string(), name.clone());
        }
        let mut mapped = resource(
            crate::state::provisioning::appsync_domain_names::APPSYNC_DOMAIN_NAME_API_ASSOCIATION,
            mapping,
        );
        if let Some(members) = mapped.as_object_mut() {
            members.insert("DependsOn".to_string(), json!([domain_id]));
        }
        added.insert(
            format!("{logical_id}{DOMAIN_ASSOCIATION_SUFFIX}"),
            conditioned(mapped, condition),
        );
    }
    let mut sources = data_sources(logical_id, &api, properties, condition);
    // A function or a resolver may name the NONE data source rather than one the declaration
    // writes out — a pipeline step that resolves a field from what ran before it reads no
    // backend at all — and `CreateFunction` requires a data source that EXISTS. So the one that
    // naming asks for is created with the declaration's estate, under that name.
    if names_the_none_data_source(properties, &sources.names) {
        let id = format!("{logical_id}{NONE_DATA_SOURCE_SUFFIX}");
        let mut members = Map::new();
        members.insert(API_ID.to_string(), api.clone());
        members.insert("Name".to_string(), json!(NONE_DATA_SOURCE));
        members.insert("Type".to_string(), json!(NONE_DATA_SOURCE));
        sources.names.insert(
            NONE_DATA_SOURCE.to_string(),
            json!({ "Fn::GetAtt": [id.clone(), "Name"] }),
        );
        sources.resources.push((
            id,
            conditioned(
                resource(crate::state::template::APPSYNC_DATA_SOURCE, members),
                condition,
            ),
        ));
    }
    for (id, source) in &sources.resources {
        added.insert(id.clone(), source.clone());
    }
    let functions = functions(logical_id, &api, properties, &sources.names, condition);
    for (id, function) in &functions.resources {
        added.insert(id.clone(), function.clone());
    }
    for (id, resolver) in resolvers(
        logical_id,
        &api,
        properties,
        &sources.names,
        &functions.names,
        condition,
    ) {
        added.insert(id, resolver);
    }
}

/// The value a function or a resolver names the data source that reads NO backend by, which is
/// also the `DataSourceType` such a data source is created as, and the logical-id suffix the one
/// the expansion creates for it carries.
const NONE_DATA_SOURCE: &str = "NONE";
const NONE_DATA_SOURCE_SUFFIX: &str = "NoneDataSource";

/// Whether any function or resolver of the declaration names the NONE data source without the
/// declaration writing one out under that key.
fn names_the_none_data_source(properties: &Value, declared: &BTreeMap<String, Value>) -> bool {
    if declared.contains_key(NONE_DATA_SOURCE) {
        return false;
    }
    let names_it = |executable: &Value| {
        executable.get(DATA_SOURCE).and_then(Value::as_str) == Some(NONE_DATA_SOURCE)
    };
    object(properties.get(FUNCTIONS)).values().any(names_it)
        || object(properties.get(RESOLVERS))
            .values()
            .any(|fields| object(Some(fields)).values().any(names_it))
}

/// The properties the `AWS::AppSync::GraphQLApi` a declaration becomes is created with: the
/// authorization it admits requests under, the logging it writes, and everything the two types
/// spell the same way.
///
/// The API's NAME is the declaration's own where it states one, and its logical id otherwise —
/// the name a declaration that states none is created under, `CreateGraphqlApi` taking one
/// either way.
fn api_properties(logical_id: &str, properties: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("Name".to_string(), json!(logical_id));
    let auth = properties.get(AUTH).cloned().unwrap_or(Value::Null);
    if let Some(kind) = auth.get(AUTH_TYPE) {
        out.insert("AuthenticationType".to_string(), kind.clone());
    }
    for (property, member) in AUTH_PROVIDERS {
        if let Some(value) = auth.get(*property) {
            out.insert((*member).to_string(), value.clone());
        }
    }
    if let Some(Value::Array(providers)) = auth.get(ADDITIONAL) {
        out.insert(
            "AdditionalAuthenticationProviders".to_string(),
            Value::Array(providers.iter().map(additional_provider).collect()),
        );
    }
    copy_through(&mut out, properties, API_PASSTHROUGH);
    if let Some(logging) = log_config(properties.get(LOGGING)) {
        out.insert(LOG_CONFIG.to_string(), logging);
    }
    if let Some(tags) = properties.get("Tags") {
        out.insert("Tags".to_string(), tag_list(Some(tags), None));
    }
    out
}

/// One `Auth.Additional` entry as the additional provider AppSync takes: the same reading the
/// primary provider gets, under the member names that list's own entries carry.
fn additional_provider(declared: &Value) -> Value {
    let mut out = Map::new();
    if let Some(kind) = declared.get(AUTH_TYPE) {
        out.insert("AuthenticationType".to_string(), kind.clone());
    }
    for (property, member) in AUTH_PROVIDERS {
        if let Some(value) = declared.get(*property) {
            out.insert((*member).to_string(), value.clone());
        }
    }
    Value::Object(out)
}

/// The `LogConfig` a declaration's `Logging` asks for: the members it states, or — where it is
/// the plain `true` that asks for logging and says no more — the level that logs everything.
///
/// `None` where the declaration states no logging at all, or states `false`: an API nobody
/// asked to log carries no logging configuration.
fn log_config(logging: Option<&Value>) -> Option<Value> {
    match logging {
        Some(Value::Object(members)) => Some(Value::Object(members.clone())),
        _ => match declared_flag(logging) {
            Some(true) => Some(json!({ "FieldLogLevel": LOG_EVERYTHING })),
            _ => None,
        },
    }
}

/// The properties of the `AWS::AppSync::GraphQLSchema` the declared schema becomes, or `None`
/// where the declaration states no schema at all — there being no document to install.
///
/// A schema held in Amazon S3 travels as the LOCATION itself (`DefinitionS3Location`: "the
/// location of a `.graphql` file"), the way the code of a function does.
fn schema_properties(properties: &Value, api: &Value) -> Option<Map<String, Value>> {
    let mut out = Map::new();
    out.insert(API_ID.to_string(), api.clone());
    if let Some(definition) = properties.get(SCHEMA_INLINE) {
        out.insert("Definition".to_string(), definition.clone());
        return Some(out);
    }
    let location = properties
        .get(SCHEMA_URI)
        .filter(|stated| !stated.is_null())?
        .clone();
    out.insert("DefinitionS3Location".to_string(), location);
    Some(out)
}

/// The properties of the `AWS::AppSync::ApiKey` one declared key becomes: the API it is made
/// on, its description, and the instant it expires at.
fn api_key_properties(declared: &Value, api: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert(API_ID.to_string(), api.clone());
    copy_through(&mut out, declared, &["Description"]);
    if let Some(expires) = declared.get(EXPIRES_ON) {
        out.insert(EXPIRES.to_string(), expires.clone());
    }
    out
}

/// The resources one group of declarations became, and what each of them is NAMED by on the
/// AppSync side — which is how a sibling declaration that names one by key reaches it.
#[derive(Debug, Default)]
struct Expanded {
    /// Each resource, under the logical id the expansion gave it.
    resources: Vec<(String, Value)>,
    /// Each declaration's key, against the `Fn::GetAtt` that reads the name — or the id — the
    /// resource it became carries.
    names: BTreeMap<String, Value>,
}

/// The `AWS::AppSync::DataSource` resources a declaration's `DataSources` become, one per entry
/// of each kind it groups them under.
fn data_sources(
    logical_id: &str,
    api: &Value,
    properties: &Value,
    condition: Option<&Value>,
) -> Expanded {
    let mut out = Expanded::default();
    let declared = object(properties.get(DATA_SOURCES));
    for (kind, data_source_type, config_member) in DATA_SOURCE_KINDS {
        for (key, source) in object(declared.get(*kind)) {
            let id = format!("{logical_id}{}", logical_fragment(&key));
            let mut members = Map::new();
            members.insert(API_ID.to_string(), api.clone());
            members.insert(
                "Name".to_string(),
                source
                    .get("Name")
                    .cloned()
                    .unwrap_or_else(|| json!(logical_fragment(&key))),
            );
            members.insert("Type".to_string(), json!(*data_source_type));
            copy_through(&mut members, &source, &["Description", "ServiceRoleArn"]);
            if let Some(member) = config_member {
                members.insert((*member).to_string(), backend_config(kind, &source));
            }
            out.names.insert(
                key.clone(),
                json!({ "Fn::GetAtt": [id.clone(), "Name"] }),
            );
            out.resources.push((
                id,
                conditioned(
                    resource(crate::state::template::APPSYNC_DATA_SOURCE, members),
                    condition,
                ),
            ));
        }
    }
    out
}

/// The backend configuration one data source of `kind` is created with: the members that kind's
/// own configuration carries, read off the declaration under the names it spells them with.
///
/// A DynamoDB table the declaration states no Region for is the one in the Region the stack is
/// deployed in, which `AwsRegion` is required to name.
fn backend_config(kind: &str, source: &Value) -> Value {
    let dynamodb = kind == DYNAMODB_KIND;
    let members: &[(&str, &str)] = if dynamodb {
        DYNAMODB_CONFIG_MEMBERS
    } else {
        LAMBDA_CONFIG_MEMBERS
    };
    let mut out = Map::new();
    for (property, member) in members {
        if let Some(value) = source.get(*property) {
            out.insert((*member).to_string(), value.clone());
        }
    }
    if dynamodb && !out.contains_key("AwsRegion") {
        out.insert("AwsRegion".to_string(), json!({ "Ref": STACK_REGION }));
    }
    Value::Object(out)
}

/// The `AWS::AppSync::FunctionConfiguration` resources a declaration's `Functions` become, one
/// per function it writes under that property.
fn functions(
    logical_id: &str,
    api: &Value,
    properties: &Value,
    sources: &BTreeMap<String, Value>,
    condition: Option<&Value>,
) -> Expanded {
    let mut out = Expanded::default();
    for (key, function) in object(properties.get(FUNCTIONS)) {
        let id = format!("{logical_id}{}", logical_fragment(&key));
        let mut members = Map::new();
        members.insert(API_ID.to_string(), api.clone());
        members.insert(
            "Name".to_string(),
            function
                .get("Name")
                .cloned()
                .unwrap_or_else(|| json!(logical_fragment(&key))),
        );
        copy_through(&mut members, &function, EXECUTABLE_PASSTHROUGH);
        carry_code(&mut members, &function);
        carry_runtime(&mut members, &function);
        // A function that runs its MAPPING TEMPLATES rather than code is created with the one
        // template version AppSync supports, which that call requires of such a definition.
        if !members.contains_key(RUNTIME) {
            members
                .entry(FUNCTION_VERSION.to_string())
                .or_insert_with(|| json!(MAPPING_TEMPLATE_VERSION));
        }
        carry_named(&mut members, &function, DATA_SOURCE, DATA_SOURCE_NAME, sources);
        if let Some(sync) = function.get(SYNC) {
            members.insert(SYNC_CONFIG.to_string(), sync.clone());
        }
        out.names.insert(
            key.clone(),
            json!({ "Fn::GetAtt": [id.clone(), "FunctionId"] }),
        );
        out.resources.push((
            id,
            conditioned(
                resource(
                    crate::state::template::APPSYNC_FUNCTION_CONFIGURATION,
                    members,
                ),
                condition,
            ),
        ));
    }
    out
}

/// The `AWS::AppSync::Resolver` resources a declaration's `Resolvers` become: one per field
/// written under each type the property groups them by.
///
/// Each resolver DEPENDS ON the schema: it is attached to a field of a type the schema
/// declares, so the schema has to be installed before AppSync can be asked for it.
fn resolvers(
    logical_id: &str,
    api: &Value,
    properties: &Value,
    sources: &BTreeMap<String, Value>,
    functions: &BTreeMap<String, Value>,
    condition: Option<&Value>,
) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for (type_name, fields) in object(properties.get(RESOLVERS)) {
        for (field, resolver) in object(Some(&fields)) {
            let mut members = Map::new();
            members.insert(API_ID.to_string(), api.clone());
            members.insert("TypeName".to_string(), json!(type_name.clone()));
            members.insert(
                FIELD_NAME.to_string(),
                resolver
                    .get(FIELD_NAME)
                    .cloned()
                    .unwrap_or_else(|| json!(field.clone())),
            );
            copy_through(&mut members, &resolver, EXECUTABLE_PASSTHROUGH);
            carry_code(&mut members, &resolver);
            carry_runtime(&mut members, &resolver);
            carry_named(
                &mut members,
                &resolver,
                DATA_SOURCE,
                DATA_SOURCE_NAME,
                sources,
            );
            if let Some(Value::Array(pipeline)) = resolver.get(PIPELINE) {
                members.insert("Kind".to_string(), json!(PIPELINE_KIND));
                members.insert(
                    "PipelineConfig".to_string(),
                    json!({ "Functions": pipeline.iter().map(|named| referenced(named, functions)).collect::<Vec<Value>>() }),
                );
            }
            if let Some(caching) = resolver.get(CACHING) {
                members.insert(CACHING_CONFIG.to_string(), caching.clone());
            }
            if let Some(sync) = resolver.get(SYNC) {
                members.insert(SYNC_CONFIG.to_string(), sync.clone());
            }
            let mut expanded = resource(crate::state::template::APPSYNC_RESOLVER, members);
            if let Some(resource_members) = expanded.as_object_mut() {
                resource_members.insert(
                    "DependsOn".to_string(),
                    json!([format!("{logical_id}{SCHEMA_SUFFIX}")]),
                );
            }
            out.push((
                format!(
                    "{logical_id}{}{}",
                    logical_fragment(&type_name),
                    logical_fragment(&field)
                ),
                conditioned(expanded, condition),
            ));
        }
    }
    out
}

/// Carry the RUNTIME a function or a resolver runs on, under the member names
/// `AppSyncRuntime` carries them in: the version a declaration states as `Version` is the
/// `RuntimeVersion` that shape requires, and a declaration already spelling it that way is
/// carried as it stands.
///
/// Both members of that shape are REQUIRED, and each admits exactly one value today, so a
/// declaration that states the CODE a definition runs and leaves the runtime — or either of its
/// members — unsaid is created with the one runtime that code can run on ([`APPSYNC_JS`]). A
/// declaration that states no code at all runs its mapping templates instead, so no runtime is
/// stated for it.
fn carry_runtime(members: &mut Map<String, Value>, declared: &Value) {
    let runtime = declared.get(RUNTIME).filter(|stated| !stated.is_null());
    if runtime.is_none() && !members.contains_key(CODE) && !members.contains_key(CODE_S3_LOCATION)
    {
        return;
    }
    let stated = runtime.and_then(Value::as_object);
    let mut out = Map::new();
    for (member, value) in stated.into_iter().flatten() {
        let member = if member == RUNTIME_VERSION_DECLARED {
            RUNTIME_VERSION.to_string()
        } else {
            member.clone()
        };
        out.insert(member, value.clone());
    }
    out.entry("Name".to_string())
        .or_insert_with(|| json!(APPSYNC_JS));
    out.entry(RUNTIME_VERSION.to_string())
        .or_insert_with(|| json!(APPSYNC_JS_VERSION));
    members.insert(RUNTIME.to_string(), Value::Object(out));
}

/// Carry the CODE a function or a resolver runs: the document the declaration writes inline, or
/// the Amazon S3 object it names — whichever it states.
///
/// The AppSync types carry that object as the LOCATION itself (`CodeS3Location`: "the Amazon S3
/// endpoint"), a single value rather than the `{Bucket, Key}` document other types take, so the
/// reference travels exactly as the declaration spelled it.
fn carry_code(members: &mut Map<String, Value>, declared: &Value) {
    if let Some(code) = declared.get(INLINE_CODE) {
        members.insert(CODE.to_string(), code.clone());
        return;
    }
    if let Some(location) = declared.get(CODE_URI) {
        members.insert(CODE_S3_LOCATION.to_string(), location.clone());
    }
}

/// Carry a property that names a SIBLING declaration by its key: the value becomes the
/// `Fn::GetAtt` that reads what the resource that key became is named by, so CloudFormation
/// creates it first and the name is the one AppSync really assigned.
fn carry_named(
    members: &mut Map<String, Value>,
    declared: &Value,
    property: &str,
    member: &str,
    expanded: &BTreeMap<String, Value>,
) {
    if let Some(named) = declared.get(property) {
        members.insert(member.to_string(), referenced(named, expanded));
    }
}

/// One named sibling as the value that reaches it: the `Fn::GetAtt` of the resource its key
/// became, or the value exactly as the declaration states it where no declaration of this API
/// carries that key — which is what naming a resource of another stack states.
fn referenced(named: &Value, expanded: &BTreeMap<String, Value>) -> Value {
    named
        .as_str()
        .and_then(|key| expanded.get(key).cloned())
        .unwrap_or_else(|| named.clone())
}

/// The value every child of the API names the API by: the `ApiId` the expanded API publishes,
/// which is the id AWS AppSync minted for it.
fn api_reference(logical_id: &str) -> Value {
    json!({ "Fn::GetAtt": [logical_id, API_ID] })
}
