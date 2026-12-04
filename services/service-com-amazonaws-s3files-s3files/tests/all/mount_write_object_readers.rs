// SPDX-License-Identifier: CC0-1.0

//! What the OBJECT STORE holds for a file written through an S3 Files mount, as seen through
//! EVERY reader of an object rather than through one of them.
//!
//! RULE under test: a file system of this service is a view of a bucket, so a file written
//! through a mount of it IS an object of that bucket at the file system's prefix followed by the
//! file's path — not a special case one reader of the store knows about. So each of the store's
//! readers answers for that key out of the one object the write materialised: `GetObject` serves
//! its bytes, `HeadObject` reports the same properties and the same user metadata with no body,
//! and a `ListObjectsV2` of the file system's prefix lists the key with the size the file holds.
//! A file taken away through the mount is an object taken out of the bucket, so none of the
//! three answers for the key afterwards.
//!
//! Beside it: the file-system attributes the write stamps are STORED with the object rather than
//! made up for a read, so two reads and two readers report the same text, and the attributes a
//! later write of the same file carries are still the entry's own.
//!
//! This is the round trip the premise of the service rests on and the one a data-landing check
//! performs: write through the file system, then look for the key with the object store's own
//! API — with the lister, which is how such a check asks whether anything landed at all.
//!
//! The bucket, the file system and the mount target are created through the front door — the
//! object store's own API and S3 Files' own restJson1 routes, with the subnets minted by Amazon
//! EC2 on the same engine — and the mount is performed the way it is performed in a machine,
//! through the client programs this service hands the component that reaches into one. Nothing
//! reaches into a state struct: every fact is written and read through the service that owns it.
//! The harness is the one the write-through suite beside this one stands up
//! ([`crate::native_mount_write_through`]).
//!
//! The rows span what the rule generalises over: how many bytes the file holds (none, a few,
//! tens), how deep under the mount point it lies (the mount root, one directory, two) and what
//! its name states (a text type, a structured one, none at all).
//!
//! Nothing here sleeps, waits a span or asserts on elapsed time: the control plane is polled for
//! the CONDITION it reports, and every read is made at the instant the case makes it.

use std::collections::BTreeMap;
use std::time::SystemTime;

use service_com_amazonaws_s3files_s3files::state;
use service_common::posix_shell_session::ProgramFiles;

use crate::native_mount_write_through::{
    entry, run, write_through, Aws, Machine, MOUNT_OPTIONS, MOUNT_POINT, SUCCESS,
};

/// The prefix the file system of this suite is scoped to, so the keys read back are the prefixed
/// ones and the listing is a listing of that prefix.
const PREFIX: &str = "landing/";

/// Every user-metadata name the write-through stamps onto an object, which is the whole set a
/// reader of the object finds there.
const STAMPED_ATTRIBUTES: [&str; 8] = [
    state::FILE_OWNER_METADATA,
    state::FILE_GROUP_METADATA,
    state::FILE_PERMISSIONS_METADATA,
    state::FILE_BIRTH_TIME_METADATA,
    state::FILE_ACCESS_TIME_METADATA,
    state::FILE_MODIFIED_TIME_METADATA,
    state::FILE_SYSTEM_METADATA,
    state::USER_AGENT_METADATA,
];

/// One file a case writes through the mount: the path under the mount point, the bytes it holds
/// and the media type its own name states.
struct Row {
    case: &'static str,
    path: &'static str,
    payload: &'static str,
    content_type: &'static str,
}

/// The table: three sizes including an empty file, three depths under the mount point, and three
/// kinds of name — a text type, a structured one and a name stating no media type at all.
const ROWS: &[Row] = &[
    Row {
        case: "a text file at the mount root",
        path: "landed.txt",
        payload: "bytes written through the mount",
        content_type: "text/plain",
    },
    Row {
        case: "an empty file one directory down",
        path: "day/empty.txt",
        payload: "",
        content_type: "text/plain",
    },
    Row {
        case: "a structured document one directory down",
        path: "day/report.json",
        payload: "{\"rows\":2}",
        content_type: "application/json",
    },
    Row {
        case: "a file whose name states no media type, two directories down",
        path: "day/hour/payload",
        payload: "a longer run of bytes than any row above it holds",
        content_type: "application/octet-stream",
    },
];

/// The user metadata a `HeadObject` reports, as a map.
fn head_metadata(
    read: &::aws_sdk_s3::operation::head_object::HeadObjectOutput,
) -> BTreeMap<String, String> {
    read.metadata()
        .map(|metadata| {
            metadata
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// The client programs of one machine, as this service hands them to the component that reaches
/// into a machine.
type Client = Box<dyn ::service_common::posix_shell_session::EnvironmentPrograms>;

/// A file system of this suite with a mount target in the account's own subnet, mounted on one
/// machine: the file system's id, the client programs and the machine.
async fn mounted(aws: &Aws, bucket: &str) -> (String, Client, Machine) {
    let (subnet_id, vpc_id) = aws.account_subnet().await;
    let bucket_arn = aws.bucket(bucket).await;
    let file_system_id = aws.file_system(&bucket_arn, PREFIX).await;
    aws.mount_target(&file_system_id, &subnet_id).await;
    let client = aws.client(SystemTime::now(), Some(&vpc_id));
    let mut machine = Machine::new();
    assert_eq!(
        run(
            &*client,
            &mut machine,
            &format!("mount -t s3files -o {MOUNT_OPTIONS} {file_system_id}:/ {MOUNT_POINT}")
        ),
        SUCCESS,
        "the documented mount of file system {file_system_id} must succeed"
    );
    (file_system_id, client, machine)
}

/// RULE: the object a mount write materialises is answered for by every reader of the store —
/// `GetObject`, `HeadObject` and a `ListObjectsV2` of the file system's prefix — and a file
/// removed through the mount is answered for by none of them.
#[tokio::test]
async fn every_reader_of_the_store_serves_the_key_a_mount_write_landed_at() {
    let aws = Aws::new();
    let bucket = "s3files-landed-keys";
    let (_file_system_id, _client, mut machine) = mounted(&aws, bucket).await;

    for row in ROWS {
        let case = row.case;
        write_through(&mut machine, case, row.path, row.payload);
        let key = format!("{PREFIX}{}", row.path);

        // The LISTER, which is what a data-landing check asks: the key is in the listing of the
        // file system's own prefix, with the size the file holds.
        let listed = aws
            .s3()
            .list_objects_v2()
            .bucket(bucket)
            .prefix(PREFIX)
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the listing must be served: {error:?}"));
        let found = listed
            .contents()
            .iter()
            .find(|object| object.key() == Some(key.as_str()));
        assert_eq!(
            found.and_then(::aws_sdk_s3::types::Object::size),
            Some(i64::try_from(row.payload.len()).expect("a payload of this size")),
            "case {case:?}: expected {key:?} in the listing of {PREFIX:?} carrying the {} bytes \
             written, got {:?}",
            row.payload.len(),
            listed.contents()
        );

        // The HEAD, which is what an "object exists" precondition asks: the same properties the
        // body read reports, without the body.
        let head = aws
            .s3()
            .head_object()
            .bucket(bucket)
            .key(&key)
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: {key:?} must be reported: {error:?}"));
        assert_eq!(
            (
                head.content_length(),
                head.content_type().map(ToString::to_string)
            ),
            (
                Some(i64::try_from(row.payload.len()).expect("a payload of this size")),
                Some(row.content_type.to_string())
            ),
            "case {case:?}: expected the head of {key:?} to report the file's size and the media \
             type its name states, got {head:?}"
        );

        // And the body read itself, which is the bytes the file holds.
        let read = aws
            .object(bucket, &key)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: {key:?} must be served: {error:?}"));
        let head_etag = head.e_tag().map(ToString::to_string);
        let read_etag = read.e_tag().map(ToString::to_string);
        let body = read
            .body
            .collect()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: {key:?} must arrive in full: {error:?}"))
            .into_bytes()
            .to_vec();
        assert_eq!(
            String::from_utf8_lossy(&body),
            row.payload,
            "case {case:?}: expected the bytes written through the mount at {key:?}, got {:?}",
            String::from_utf8_lossy(&body)
        );
        assert!(
            head_etag.as_ref().is_some_and(|tag| !tag.is_empty()) && head_etag == read_etag,
            "case {case:?}: expected one object behind both readers of {key:?}, got {head_etag:?} \
             and {read_etag:?}"
        );
    }

    // A file taken away through the mount is an object taken out of the bucket, so no reader
    // answers for its key any more — while the keys of the files still there are untouched.
    let removed = ROWS[0].path;
    let removed_key = format!("{PREFIX}{removed}");
    assert!(
        machine.remove(&format!("{MOUNT_POINT}/{removed}")),
        "case \"a file removed through the mount\": the removal must happen"
    );
    assert!(
        aws.object(bucket, &removed_key).await.is_err(),
        "case \"a file removed through the mount\": no read of {removed_key:?} must be served"
    );
    assert!(
        aws.s3()
            .head_object()
            .bucket(bucket)
            .key(&removed_key)
            .send()
            .await
            .is_err(),
        "case \"a file removed through the mount\": no head of {removed_key:?} must be served"
    );
    let listed = aws
        .s3()
        .list_objects_v2()
        .bucket(bucket)
        .prefix(PREFIX)
        .send()
        .await
        .expect("the listing must be served after the removal");
    let keys: Vec<String> = listed
        .contents()
        .iter()
        .filter_map(|object| object.key().map(ToString::to_string))
        .collect();
    assert!(
        !keys.contains(&removed_key),
        "case \"a file removed through the mount\": expected {removed_key:?} out of the listing, \
         got {keys:?}"
    );
    for row in &ROWS[1..] {
        let kept = format!("{PREFIX}{}", row.path);
        assert!(
            keys.contains(&kept),
            "case {:?}: expected {kept:?} to outlive another file's removal, got {keys:?}",
            row.case
        );
    }
}

/// RULE: the file-system attributes a mount write stamps are STORED with the object, so every
/// reader and every read reports the same text for them — a read never makes them up — and a
/// later write of the same file still carries that entry's own creation attributes.
#[tokio::test]
async fn the_stamped_attributes_are_stored_with_the_object() {
    let aws = Aws::new();
    let bucket = "s3files-stamped-attributes";
    let (file_system_id, _client, mut machine) = mounted(&aws, bucket).await;

    for row in ROWS {
        let case = row.case;
        write_through(&mut machine, case, row.path, row.payload);
        let key = format!("{PREFIX}{}", row.path);

        let first_read = aws.object_metadata(bucket, &key).await;
        for name in STAMPED_ATTRIBUTES {
            assert!(
                !entry(&first_read, name).is_empty(),
                "case {case:?}: expected {key:?} to carry {name}, got {first_read:?}"
            );
        }
        assert_eq!(
            (
                entry(&first_read, state::FILE_OWNER_METADATA),
                entry(&first_read, state::FILE_GROUP_METADATA),
                entry(&first_read, state::FILE_PERMISSIONS_METADATA),
                entry(&first_read, state::USER_AGENT_METADATA),
            ),
            (
                "0".to_string(),
                "0".to_string(),
                "0100644".to_string(),
                state::S3_FILES_USER_AGENT.to_string(),
            ),
            "case {case:?}: expected the POSIX identity of the write and the agent that \
             performed it, got {first_read:?}"
        );
        assert!(
            entry(&first_read, state::FILE_SYSTEM_METADATA).starts_with(&file_system_id),
            "case {case:?}: expected the writing file system {file_system_id:?} to name itself on \
             {key:?}, got {first_read:?}"
        );

        // A second read of the same object, and a read through the OTHER reader: both report the
        // set the write stored, down to the text.
        let second_read = aws.object_metadata(bucket, &key).await;
        let head = aws
            .s3()
            .head_object()
            .bucket(bucket)
            .key(&key)
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: {key:?} must be reported: {error:?}"));
        assert_eq!(
            (second_read.clone(), head_metadata(&head)),
            (first_read.clone(), first_read.clone()),
            "case {case:?}: expected every read of {key:?} to report the stored attributes"
        );
    }

    // A later write of the same file is a write of that ENTRY: the attributes its creation
    // settled — the identity the file system stamped and the instant it was created at — are the
    // ones the object still carries.
    let rewritten = &ROWS[0];
    let key = format!("{PREFIX}{}", rewritten.path);
    let before = aws.object_metadata(bucket, &key).await;
    write_through(
        &mut machine,
        "a second write of the first row's file",
        rewritten.path,
        "bytes the second write left",
    );
    let after = aws.object_metadata(bucket, &key).await;
    assert_eq!(
        (
            entry(&after, state::FILE_SYSTEM_METADATA),
            entry(&after, state::FILE_BIRTH_TIME_METADATA),
        ),
        (
            entry(&before, state::FILE_SYSTEM_METADATA),
            entry(&before, state::FILE_BIRTH_TIME_METADATA),
        ),
        "case \"a second write of the first row's file\": expected the entry to keep the identity \
         and the creation instant it was created with, got {after:?} where {before:?} stood"
    );
}
