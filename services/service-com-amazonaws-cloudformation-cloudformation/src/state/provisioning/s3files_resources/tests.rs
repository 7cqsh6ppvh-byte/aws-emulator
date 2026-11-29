// SPDX-License-Identifier: CC0-1.0

//! The readers of this module that take no owning service: which type is which kind, the
//! identifier inside a handle, how a declaration is written as the request that service
//! takes, and how its answer reads back in the property vocabulary.

use super::*;

/// One deployed resource, which is all the readers below need.
fn resource(kind: Kind, physical_resource_id: &str, properties: Value) -> StoredResource {
    let resource_type = match kind {
        Kind::FileSystem => S3FILES_FILE_SYSTEM,
        Kind::AccessPoint => S3FILES_ACCESS_POINT,
        Kind::FileSystemPolicy => S3FILES_FILE_SYSTEM_POLICY,
        Kind::MountTarget => S3FILES_MOUNT_TARGET,
    };
    StoredResource {
        logical_id: "ARes".to_string(),
        resource_type: resource_type.to_string(),
        physical_resource_id: physical_resource_id.to_string(),
        attributes: BTreeMap::new(),
        metadata: None,
        properties,
        materialised: true,
        deletion_policy: None,
        update_replace_policy: None,
    }
}

/// Each of the four type names is owned by this module, and a near miss of one is not.
#[test]
fn each_type_name_names_its_kind() {
    let cases: &[(&str, Option<Kind>)] = &[
        (S3FILES_FILE_SYSTEM, Some(Kind::FileSystem)),
        (S3FILES_ACCESS_POINT, Some(Kind::AccessPoint)),
        (S3FILES_FILE_SYSTEM_POLICY, Some(Kind::FileSystemPolicy)),
        (S3FILES_MOUNT_TARGET, Some(Kind::MountTarget)),
        ("AWS::EFS::FileSystem", None),
        ("AWS::S3Files::FileSystems", None),
        ("AWS::S3::Bucket", None),
    ];
    for (resource_type, expected) in cases {
        let actual = kind_of(resource_type);
        assert_eq!(
            actual, *expected,
            "case {resource_type:?}: expected {expected:?}, got {actual:?}"
        );
    }
}

/// The identifier inside a handle, whichever of the two forms that service's own members
/// admit the handle is written in — and whichever segment the ARN nests it under.
#[test]
fn a_handle_reduces_to_the_identifier_its_calls_take() {
    let file_system_cases: &[(&str, &str, &str)] = &[
        ("a bare id", "fs-0123456789abcdef0", "fs-0123456789abcdef0"),
        (
            "the ARN that carries it",
            "arn:aws:s3files:us-east-1:000000000000:file-system/fs-0123456789abcdef0",
            "fs-0123456789abcdef0",
        ),
        (
            "an access point's ARN, whose file system is the segment before it",
            "arn:aws:s3files:eu-west-1:000000000000:file-system/fs-00000000000000001\
             /access-point/fsap-00000000000000002",
            "fs-00000000000000001",
        ),
        (
            "another partition's ARN",
            "arn:aws-cn:s3files:cn-north-1:000000000000:file-system/fs-abcdefabcdefabcde",
            "fs-abcdefabcdefabcde",
        ),
    ];
    for (case, handle, expected) in file_system_cases {
        let actual = bare_file_system_id(handle);
        assert_eq!(
            actual, *expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }

    let access_point_cases: &[(&str, &str, &str)] = &[
        (
            "a bare id",
            "fsap-00000000000000002",
            "fsap-00000000000000002",
        ),
        (
            "the ARN that carries it",
            "arn:aws:s3files:us-east-1:000000000000:file-system/fs-00000000000000001\
             /access-point/fsap-00000000000000002",
            "fsap-00000000000000002",
        ),
    ];
    for (case, handle, expected) in access_point_cases {
        let actual = bare_access_point_id(handle);
        assert_eq!(
            actual, *expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }
}

/// A declaration travels as the create's own members: the property with its initial letter
/// lower-cased, every member name inside it re-cased the same way, and the POSIX identifiers
/// the type publishes as strings read as the NUMBERS that model types them as — with the
/// octal mode bits left as the text its own member takes.
#[test]
fn a_declaration_is_written_as_the_members_that_service_takes() {
    let declared = serde_json::json!({
        "FileSystemId": "fs-0123456789abcdef0",
        "PosixUser": {"Uid": "1001", "Gid": 1002, "SecondaryGids": ["1003", 1004]},
        "RootDirectory": {
            "Path": "/app",
            "CreationPermissions": {
                "OwnerUid": "1001",
                "OwnerGid": "1001",
                "Permissions": 755
            }
        }
    });
    let request = declared_members(&declared, ACCESS_POINT_CREATE_MEMBERS)
        .expect("the declaration is shallow enough to walk");
    assert_eq!(
        Value::Object(request),
        serde_json::json!({
            "posixUser": {"uid": 1001, "gid": 1002, "secondaryGids": [1003, 1004]},
            "rootDirectory": {
                "path": "/app",
                "creationPermissions": {
                    "ownerUid": 1001,
                    "ownerGid": 1001,
                    "permissions": "755"
                }
            }
        }),
        "case \"an access point's POSIX identity\": expected the create's own members"
    );

    let declared = serde_json::json!({
        "FileSystemId": "fs-0123456789abcdef0",
        "SubnetId": "subnet-0123456789abcdef0",
        "SecurityGroups": ["sg-0123456789abcdef0"],
        "Ipv4Address": "10.0.1.7"
    });
    let request = declared_members(&declared, MOUNT_TARGET_CREATE_MEMBERS)
        .expect("the declaration is shallow enough to walk");
    assert_eq!(
        Value::Object(request),
        serde_json::json!({
            "subnetId": "subnet-0123456789abcdef0",
            "securityGroups": ["sg-0123456789abcdef0"],
            "ipv4Address": "10.0.1.7"
        }),
        "case \"a mount target's placement\": expected the create's own members"
    );
}

/// The file system a dependent declaration names is reduced to the id its calls take, and a
/// declaration naming none is refused rather than sent without it.
#[test]
fn a_dependent_declaration_names_its_file_system_or_is_refused() {
    let declared = serde_json::json!({
        "FileSystemId": "arn:aws:s3files:us-east-1:000000000000:file-system/fs-0123456789abcdef0"
    });
    let resolved = declared_file_system_id(&declared, S3FILES_MOUNT_TARGET)
        .expect("the declaration names a file system");
    assert_eq!(
        resolved, "fs-0123456789abcdef0",
        "case \"the ARN the stack published\": expected the id the calls take, got {resolved:?}"
    );

    let refusal = declared_file_system_id(&serde_json::json!({}), S3FILES_MOUNT_TARGET)
        .expect_err("a declaration naming no file system is refused");
    assert_eq!(
        (refusal.code.as_str(), refusal.message.as_str()),
        (
            NOT_IMPLEMENTED,
            "AWS::S3Files::MountTarget declares no FileSystemId"
        ),
        "case \"no file system declared\": expected the refusal to name the property"
    );
}

/// A tag set travels as the `[{key, value}]` list that service's own `Tag` spells, and the
/// reserved namespace is left off: no public call of that service writes a key in it.
#[test]
fn a_tag_set_travels_in_that_services_own_spelling() {
    let declared = serde_json::json!({"Tags": [{"Key": "Name", "Value": "shared-state"}]});
    let propagated = vec![
        ("team".to_string(), "platform".to_string()),
        (
            "aws:cloudformation:stack-name".to_string(),
            "a-stack".to_string(),
        ),
    ];
    let tags = declared_and_propagated_tags(&declared, &propagated);
    assert_eq!(
        tag_list(&tags),
        serde_json::json!([
            {"key": "Name", "value": "shared-state"},
            {"key": "team", "value": "platform"}
        ]),
        "case \"a declared tag beside a propagated one\": expected the declared and the \
         applicable propagated tag in that service's own spelling, got {tags:?}"
    );
}

/// A declared property no call here applies is REFUSED, naming it; a declaration of only
/// published properties goes through.
#[test]
fn an_unapplied_property_is_refused() {
    let cases: &[(&str, Kind, Value, Option<&str>)] = &[
        (
            "a file system's published properties",
            Kind::FileSystem,
            serde_json::json!({"Bucket": "arn:aws:s3:::a-bucket", "RoleArn": "arn:aws:iam::000000000000:role/r"}),
            None,
        ),
        (
            "a property of another service's file system",
            Kind::FileSystem,
            serde_json::json!({"Encrypted": true}),
            Some("this emulator does not apply the Encrypted property of AWS::S3Files::FileSystem"),
        ),
        (
            "several properties of another service's file system",
            Kind::FileSystem,
            serde_json::json!({"Encrypted": true, "PerformanceMode": "generalPurpose"}),
            Some(
                "this emulator does not apply the Encrypted, PerformanceMode properties of \
                 AWS::S3Files::FileSystem",
            ),
        ),
        (
            "a mount target's published properties",
            Kind::MountTarget,
            serde_json::json!({"FileSystemId": "fs-0123456789abcdef0", "SubnetId": "subnet-0"}),
            None,
        ),
        (
            "a policy property the type does not publish",
            Kind::FileSystemPolicy,
            serde_json::json!({"FileSystemId": "fs-0123456789abcdef0", "BypassPolicyLockoutSafetyCheck": true}),
            Some(
                "this emulator does not apply the BypassPolicyLockoutSafetyCheck property of \
                 AWS::S3Files::FileSystemPolicy",
            ),
        ),
    ];
    for (case, kind, properties, expected) in cases {
        let resource_type = resource(*kind, "an-id", Value::Null).resource_type;
        let actual = refuse_unapplied_properties(properties, &resource_type, *kind);
        match expected {
            None => assert!(
                actual.is_ok(),
                "case {case:?}: expected the declaration to go through, got {actual:?}"
            ),
            Some(message) => {
                let refusal = actual.expect_err("the declaration carries an unapplied property");
                assert_eq!(
                    refusal.message, *message,
                    "case {case:?}: expected {message:?}, got {:?}",
                    refusal.message
                );
            }
        }
    }
}

/// That service's own read reads back in the property vocabulary, which is what the drift
/// comparison is made of: each member under the property it is, nested members included.
#[test]
fn a_read_reads_back_in_the_property_vocabulary() {
    let read = serde_json::json!({
        "fileSystemId": "fs-0123456789abcdef0",
        "fileSystemArn": "arn:aws:s3files:us-east-1:000000000000:file-system/fs-0123456789abcdef0",
        "bucket": "arn:aws:s3:::a-bucket",
        "prefix": "data/",
        "roleArn": "arn:aws:iam::000000000000:role/r",
        "status": "available",
        "tags": [{"key": "Name", "value": "shared-state"}]
    });
    assert_eq!(
        reported_configuration(Kind::FileSystem, &read),
        serde_json::json!({
            "Bucket": "arn:aws:s3:::a-bucket",
            "Prefix": "data/",
            "RoleArn": "arn:aws:iam::000000000000:role/r",
            "Tags": [{"Key": "Name", "Value": "shared-state"}]
        }),
        "case \"a file system's read\": expected the declaration it reports back"
    );

    let read = serde_json::json!({
        "mountTargetId": "fsmt-0123456789abcdef0",
        "fileSystemId": "fs-0123456789abcdef0",
        "subnetId": "subnet-0123456789abcdef0",
        "securityGroups": ["sg-0123456789abcdef0"],
        "vpcId": "vpc-0123456789abcdef0",
        "networkInterfaceId": "eni-0123456789abcdef0",
        "availabilityZoneId": "use1-az1",
        "status": "available"
    });
    assert_eq!(
        reported_configuration(Kind::MountTarget, &read),
        serde_json::json!({
            "FileSystemId": "fs-0123456789abcdef0",
            "SubnetId": "subnet-0123456789abcdef0",
            "SecurityGroups": ["sg-0123456789abcdef0"]
        }),
        "case \"a mount target's read\": expected the declaration it reports back"
    );
    assert_eq!(
        mount_target_attributes(&read, "fsmt-0123456789abcdef0"),
        BTreeMap::from([
            (
                AVAILABILITY_ZONE_ID_ATTRIBUTE.to_string(),
                "use1-az1".to_string()
            ),
            (
                MOUNT_TARGET_ID_ATTRIBUTE.to_string(),
                "fsmt-0123456789abcdef0".to_string()
            ),
            (
                NETWORK_INTERFACE_ID_ATTRIBUTE.to_string(),
                "eni-0123456789abcdef0".to_string()
            ),
            (STATUS_ATTRIBUTE.to_string(), "available".to_string()),
            (
                VPC_ID_ATTRIBUTE.to_string(),
                "vpc-0123456789abcdef0".to_string()
            ),
        ]),
        "case \"a mount target's read\": expected the attributes the type publishes"
    );
}

/// The idempotency token is the identifier inside the resource's own computed identity, so
/// two resources of one stack never share one and a re-deployment of the same declaration
/// carries the same token.
#[test]
fn the_creation_token_is_the_resources_own_identifier() {
    let one = resource(
        Kind::FileSystem,
        "arn:aws:s3files:us-east-1:000000000000:file-system/fs-00000000000000001",
        Value::Null,
    );
    let another = resource(
        Kind::FileSystem,
        "arn:aws:s3files:us-east-1:000000000000:file-system/fs-00000000000000002",
        Value::Null,
    );
    let (first, second) = (creation_token(&one), creation_token(&another));
    assert_eq!(
        first, "fs-00000000000000001",
        "case \"a computed ARN\": expected the identifier inside it, got {first:?}"
    );
    assert_ne!(
        first, second,
        "case \"two resources of one stack\": expected different tokens, got {first:?} twice"
    );
    assert!(
        first.chars().count() <= MAX_CLIENT_TOKEN,
        "case \"a computed ARN\": expected a token the member admits, got {first:?}"
    );

    let unnamed = resource(Kind::AccessPoint, "", Value::Null);
    assert_eq!(
        creation_token(&unnamed),
        "ARes",
        "case \"no computed identity yet\": expected the logical id to stand in"
    );
}
