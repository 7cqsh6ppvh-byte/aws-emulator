// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the FORM an image frame is served in.
//!
//! RULE: `GetImageFrame` serves the frame as a JPEG 2000 file — a payload opening with the
//! 12-byte JP2 signature box, a chain of well-formed JP2 boxes including the `jp2c`
//! codestream box, and a codestream opening with the SOC and SIZ markers whose SIZ fields
//! report the geometry the imported instance's own image pixel description declares:
//! `Xsiz - XOsiz` is Columns, `Ysiz - YOsiz` is Rows, `Csiz` is Samples per Pixel and each
//! component's `Ssiz` is Bits Allocated. The encode is reversible, so the samples a
//! decoder reads back out of the file are the samples the instance carried.
//!
//! The rows differ along what the rule generalises over: the raster's size (square, wide,
//! tall, one pixel), its sample width (8-bit and 16-bit) and its component count (one
//! greyscale channel and three colour channels) — none of which the issue's single 8-bit
//! monochrome instance covers. The second suite is the rule's edge: pixel data that is NOT
//! the raster its instance declares, and a raster the codec does not carry back unchanged,
//! are stored as they arrived, because a file whose samples a decoder reads back
//! differently is not the frame that was imported.
//!
//! The import's READ of an S3 prefix is `aws_emulator_router`'s
//! `medical_imaging_dicom_import` suite, where S3 is mounted beside this service; what
//! each case here drives is the half this crate owns — the instances an import delivers
//! (`crate::import_job_image_set_delivery`'s harness, which puts them in flight through
//! the crate's own `imported_image_sets`) and the frame read that follows, over HTTP.

use std::time::SystemTime;

use service_com_amazonaws_medicalimaging_ahigatewayservice::ops::types::DICOMTags;
use service_com_amazonaws_medicalimaging_ahigatewayservice::state::{
    is_jpeg2000_file, store_imported_frame, ImageSetInstance, ImportedInstance,
    PixelDescription, JP2_SIGNATURE_BOX,
};

use crate::datastore_lifecycle::Emulator;
use crate::image_frames::get_image_frame;
use crate::import_job_image_set_delivery::{make_import_due, put_import_in_flight, start_import};

/// How far out the instants a case holds in flight are pushed, so the window the import
/// exists in lasts the whole of that case instead of its span being raced.
const HELD: std::time::Duration = std::time::Duration::from_secs(3600);

/// The marker a JPEG 2000 codestream opens with (SOC) followed by the one that carries the
/// image and tile size (SIZ) — `ff4f ff51`, as ISO/IEC 15444-1 spells them.
const SOC_SIZ: [u8; 4] = [0xff, 0x4f, 0xff, 0x51];

/// The box type of the JP2 box holding the codestream.
const JP2C_BOX_TYPE: &[u8; 4] = b"jp2c";

/// One raster an imported instance carries: its image pixel description and the samples
/// under it.
struct Raster {
    case: &'static str,
    rows: u32,
    columns: u32,
    samples_per_pixel: u32,
    bits_allocated: u32,
    /// `1` for two's-complement signed samples, as DICOM's Pixel Representation spells it.
    pixel_representation: u32,
}

impl Raster {
    /// How many bytes one sample of this raster occupies.
    fn bytes_per_sample(&self) -> usize {
        usize::try_from(self.bits_allocated / 8).expect("a sample width of one or two bytes")
    }

    /// How many samples the raster holds.
    fn sample_count(&self) -> usize {
        usize::try_from(self.rows * self.columns * self.samples_per_pixel)
            .expect("a raster this host can address")
    }

    /// The sample values this raster carries, one per component sample in DICOM's
    /// interleaved order — a ramp that differs row by row and component by component, so a
    /// decoded sample can be compared against the one that was imported rather than
    /// against a constant.
    fn samples(&self) -> Vec<i32> {
        let span = i32::try_from(self.sample_count()).expect("a raster this host can address");
        (0..span)
            .map(|index| {
                let magnitude = match self.bits_allocated {
                    8 => (index * 7) % 251,
                    _ => (index * 517) % 32_749,
                };
                if self.pixel_representation == 1 && index % 2 == 0 {
                    -magnitude
                } else {
                    magnitude
                }
            })
            .collect()
    }

    /// The pixel data a DICOM instance carrying this raster holds: every sample written at
    /// the width the description declares, little-endian, as every transfer syntax this
    /// service reads pixel data from writes one.
    fn pixel_data(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.sample_count() * self.bytes_per_sample());
        for sample in self.samples() {
            match (self.bits_allocated, self.pixel_representation) {
                (8, 1) => bytes.extend_from_slice(&(sample as i8).to_le_bytes()),
                (8, _) => bytes.extend_from_slice(&(sample as u8).to_le_bytes()),
                (_, 1) => bytes.extend_from_slice(&(sample as i16).to_le_bytes()),
                _ => bytes.extend_from_slice(&(sample as u16).to_le_bytes()),
            }
        }
        bytes
    }

    /// This raster's image pixel description, as the import reads one off a DICOM file.
    fn description(&self) -> PixelDescription {
        PixelDescription {
            rows: Some(self.rows),
            columns: Some(self.columns),
            samples_per_pixel: Some(self.samples_per_pixel),
            bits_allocated: Some(self.bits_allocated),
            pixel_representation: Some(self.pixel_representation),
        }
    }
}

/// The rasters the table spans: the issue's 8-bit monochrome square, a wide and a tall
/// one, a single pixel, a 16-bit instance and a three-channel colour raster.
fn rasters() -> Vec<Raster> {
    vec![
        Raster {
            case: "8-bit monochrome 8x8",
            rows: 8,
            columns: 8,
            samples_per_pixel: 1,
            bits_allocated: 8,
            pixel_representation: 0,
        },
        Raster {
            case: "8-bit monochrome 4x16, wider than it is tall",
            rows: 4,
            columns: 16,
            samples_per_pixel: 1,
            bits_allocated: 8,
            pixel_representation: 0,
        },
        Raster {
            case: "8-bit monochrome 16x4, taller than it is wide",
            rows: 16,
            columns: 4,
            samples_per_pixel: 1,
            bits_allocated: 8,
            pixel_representation: 0,
        },
        Raster {
            case: "8-bit monochrome 1x1, the smallest raster there is",
            rows: 1,
            columns: 1,
            samples_per_pixel: 1,
            bits_allocated: 8,
            pixel_representation: 0,
        },
        Raster {
            case: "16-bit monochrome 8x8",
            rows: 8,
            columns: 8,
            samples_per_pixel: 1,
            bits_allocated: 16,
            pixel_representation: 0,
        },
        Raster {
            case: "8-bit colour 5x5, three samples per pixel",
            rows: 5,
            columns: 5,
            samples_per_pixel: 3,
            bits_allocated: 8,
            pixel_representation: 0,
        },
    ]
}

/// One instance an import read, carrying `pixel_data` under the description `description`
/// — put through the read's own `store_imported_frame`, so the frame it carries is in the
/// form the service stores and serves it in, exactly as a read of an object leaves it.
fn instance(
    sop_instance_uid: &str,
    description: PixelDescription,
    pixel_data: Vec<u8>,
) -> ImportedInstance {
    let mut instance = ImportedInstance {
        source_key: Some(format!("in/{sop_instance_uid}.dcm")),
        study_instance_uid: Some("1.2.840.113619.9.1".to_string()),
        series_instance_uid: Some(format!("1.2.840.113619.9.1.{sop_instance_uid}")),
        sop_instance_uid: Some(sop_instance_uid.to_string()),
        tags: DICOMTags {
            dicom_patient_id: Some("PID-JP2".to_string()),
            dicom_study_instance_uid: Some("1.2.840.113619.9.1".to_string()),
            dicom_series_instance_uid: Some(format!("1.2.840.113619.9.1.{sop_instance_uid}")),
            dicom_series_modality: Some("OT".to_string()),
            ..DICOMTags::default()
        },
        metadata: ImageSetInstance::default(),
        pixel_description: description,
        series_number_text: None,
        pixel_data: Some(pixel_data),
        frame_metadata: None,
    };
    store_imported_frame(&mut instance);
    instance
}

/// One JP2 box: its type and its payload.
struct Jp2Box<'a> {
    kind: [u8; 4],
    payload: &'a [u8],
}

/// Every box of the JP2 file `payload`, in the order the file carries them.
///
/// A box is a 4-byte big-endian length followed by a 4-byte type and the payload the
/// length accounts for; a length of zero means the box runs to the end of the file, which
/// is how a `jp2c` box is allowed to be written. Walking the chain is what proves the file
/// is a sequence of WELL-FORMED boxes rather than bytes that merely open with a signature.
fn jp2_boxes<'a>(case: &str, payload: &'a [u8]) -> Vec<Jp2Box<'a>> {
    let mut boxes = Vec::new();
    let mut offset = 0_usize;
    while offset < payload.len() {
        let header = payload
            .get(offset..offset + 8)
            .unwrap_or_else(|| panic!("case {case:?}: a box header at offset {offset}"));
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let kind = [header[4], header[5], header[6], header[7]];
        let end = match length {
            0 => payload.len(),
            _ => offset + length,
        };
        assert!(
            length == 0 || (length >= 8 && end <= payload.len()),
            "case {case:?}: box {:?} at offset {offset} declares {length} bytes, past the \
             {} the payload holds",
            String::from_utf8_lossy(&kind),
            payload.len()
        );
        boxes.push(Jp2Box {
            kind,
            payload: &payload[offset + 8..end],
        });
        offset = end;
    }
    boxes
}

/// What the SIZ marker segment of a codestream reports: the image's grid, its component
/// count and each component's sample width and sign.
struct Siz {
    width: u32,
    height: u32,
    components: u16,
    /// `(bit depth, signed)` per component.
    precision: Vec<(u32, bool)>,
}

/// The SIZ marker segment of the codestream `codestream`, which must open with SOC + SIZ.
fn siz(case: &str, codestream: &[u8]) -> Siz {
    assert!(
        codestream.starts_with(&SOC_SIZ),
        "case {case:?}: expected the codestream to open with SOC+SIZ {SOC_SIZ:02x?}, got {:02x?}",
        &codestream[..codestream.len().min(4)]
    );
    let read = |at: usize, width: usize| -> u64 {
        codestream
            .get(at..at + width)
            .unwrap_or_else(|| panic!("case {case:?}: {width} bytes of SIZ at offset {at}"))
            .iter()
            .fold(0_u64, |value, byte| (value << 8) | u64::from(*byte))
    };
    // The segment opens at offset 4 (past SOC and the SIZ marker) with Lsiz and Rsiz, then
    // the grid: Xsiz, Ysiz, XOsiz, YOsiz, XTsiz, YTsiz, XTOsiz, YTOsiz, then Csiz.
    let x_size = read(8, 4) as u32;
    let y_size = read(12, 4) as u32;
    let x_origin = read(16, 4) as u32;
    let y_origin = read(20, 4) as u32;
    let components = read(40, 2) as u16;
    let precision = (0..usize::from(components))
        .map(|index| {
            let ssiz = read(42 + index * 3, 1) as u32;
            ((ssiz & 0x7f) + 1, ssiz & 0x80 != 0)
        })
        .collect();
    Siz {
        width: x_size - x_origin,
        height: y_size - y_origin,
        components,
        precision,
    }
}

/// RULE (above): every frame an import delivers is served as a JPEG 2000 file whose
/// codestream reports the geometry the instance declared, and whose samples decode back to
/// the ones the instance carried.
#[tokio::test]
async fn an_imported_frame_is_served_as_a_jpeg_2000_file_with_the_declared_geometry() {
    let emulator = Emulator::new();
    let datastore_id = emulator
        .active_datastore("frame.jp2.store", "frame-jp2")
        .await;
    let job_id = start_import(&emulator, "jp2", &datastore_id, "frame-jp2-import").await;

    let rasters = rasters();
    let instances: Vec<ImportedInstance> = rasters
        .iter()
        .enumerate()
        .map(|(index, raster)| {
            instance(
                &format!("1.2.840.113619.9.1.{index}"),
                raster.description(),
                raster.pixel_data(),
            )
        })
        .collect();
    let in_flight = put_import_in_flight(
        &emulator,
        &datastore_id,
        &job_id,
        &instances,
        SystemTime::now() + HELD,
    );
    assert_eq!(
        in_flight.len(),
        rasters.len(),
        "expected one image set per instance, got {}",
        in_flight.len()
    );
    make_import_due(&emulator, "jp2", &datastore_id, &job_id);

    for (raster, one) in rasters.iter().zip(&in_flight) {
        let case = raster.case;
        let (_, (image_frame_id, _)) = one
            .frames
            .iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: expected the image set to hold one frame"));
        let served =
            get_image_frame(&emulator, &datastore_id, &one.image_set_id, image_frame_id).await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: expected HTTP 200 from GetImageFrame, got {served:?}"
        );
        let payload = served.body_bytes.clone();

        assert_eq!(
            payload.get(..JP2_SIGNATURE_BOX.len()),
            Some(JP2_SIGNATURE_BOX.as_slice()),
            "case {case:?}: expected the payload to open with the JP2 signature box \
             {JP2_SIGNATURE_BOX:02x?}, got {:02x?}",
            &payload[..payload.len().min(JP2_SIGNATURE_BOX.len())]
        );
        assert!(
            is_jpeg2000_file(&payload),
            "case {case:?}: expected the service to report its own stored form as a JPEG \
             2000 file"
        );

        let boxes = jp2_boxes(case, &payload);
        let types: Vec<String> = boxes
            .iter()
            .map(|one| String::from_utf8_lossy(&one.kind).to_string())
            .collect();
        assert!(
            types.first().map(String::as_str) == Some("jP  "),
            "case {case:?}: expected the signature box first, got {types:?}"
        );
        let codestream = boxes
            .iter()
            .find(|one| &one.kind == JP2C_BOX_TYPE)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a jp2c codestream box, got boxes {types:?}")
            })
            .payload;

        let reported = siz(case, codestream);
        assert_eq!(
            (reported.width, reported.height, reported.components),
            (
                raster.columns,
                raster.rows,
                u16::try_from(raster.samples_per_pixel).expect("a modest component count")
            ),
            "case {case:?}: expected SIZ to report the declared Columns, Rows and Samples \
             per Pixel, got {:?}",
            (reported.width, reported.height, reported.components)
        );
        for (index, (depth, signed)) in reported.precision.iter().enumerate() {
            assert_eq!(
                (*depth, *signed),
                (raster.bits_allocated, raster.pixel_representation == 1),
                "case {case:?}: expected component {index} to report the declared Bits \
                 Allocated and sign, got ({depth}, {signed})"
            );
        }

        // And the file really carries the instance's samples: decoded, component by
        // component, they are the ones the import was handed.
        let decoded = ::openjp2::Image::from_bytes(&payload)
            .unwrap_or_else(|error| panic!("case {case:?}: expected a decodable file, got {error}"));
        let components = decoded.components();
        assert_eq!(
            components.len(),
            usize::try_from(raster.samples_per_pixel).expect("a modest component count"),
            "case {case:?}: expected one decoded component per sample per pixel, got {}",
            components.len()
        );
        let samples = raster.samples();
        let stride = usize::try_from(raster.samples_per_pixel).expect("a modest component count");
        for (index, component) in components.iter().enumerate() {
            let expected: Vec<i32> = samples
                .iter()
                .skip(index)
                .step_by(stride)
                .copied()
                .collect();
            assert_eq!(
                component.data, expected,
                "case {case:?}: expected component {index} to decode back to the imported \
                 samples"
            );
        }
    }
}

/// RULE, at its edge: pixel data that is not the raster its instance declares carries no
/// geometry a codestream could be written for, and a raster the codec does not carry back
/// unchanged would decode to samples the instance never held — so either way the bytes are
/// stored as they arrived rather than served as a file that misdescribes them.
///
/// The rows differ along how the declaration and the bytes disagree: no declaration at
/// all, a raster larger than the bytes, a raster smaller than them, a sample width this
/// service lays no raster out in, and a signed raster, whose negative samples this codec
/// does not return unchanged.
#[tokio::test]
async fn pixel_data_that_is_not_the_declared_raster_is_stored_as_it_arrived() {
    let emulator = Emulator::new();
    let datastore_id = emulator
        .active_datastore("frame.raw.store", "frame-raw")
        .await;
    let job_id = start_import(&emulator, "raw", &datastore_id, "frame-raw-import").await;

    let bytes: Vec<u8> = (0..64_u32).map(|index| (index * 7 % 251) as u8).collect();
    let rows: Vec<(&str, PixelDescription)> = vec![
        ("no image pixel description at all", PixelDescription::default()),
        (
            "a raster larger than the bytes",
            PixelDescription {
                rows: Some(16),
                columns: Some(16),
                samples_per_pixel: Some(1),
                bits_allocated: Some(8),
                pixel_representation: Some(0),
            },
        ),
        (
            "a raster smaller than the bytes",
            PixelDescription {
                rows: Some(4),
                columns: Some(4),
                samples_per_pixel: Some(1),
                bits_allocated: Some(8),
                pixel_representation: Some(0),
            },
        ),
        (
            "a sample width this service lays no raster out in",
            PixelDescription {
                rows: Some(8),
                columns: Some(8),
                samples_per_pixel: Some(1),
                bits_allocated: Some(12),
                pixel_representation: Some(0),
            },
        ),
        (
            // The bytes ARE the declared raster here: what stops the encode is that a
            // signed sample does not come back out of this codec unchanged.
            "a signed 8x8 raster of two's-complement samples",
            PixelDescription {
                rows: Some(8),
                columns: Some(8),
                samples_per_pixel: Some(1),
                bits_allocated: Some(8),
                pixel_representation: Some(1),
            },
        ),
    ];

    let instances: Vec<ImportedInstance> = rows
        .iter()
        .enumerate()
        .map(|(index, (_, description))| {
            instance(
                &format!("1.2.840.113619.9.2.{index}"),
                *description,
                bytes.clone(),
            )
        })
        .collect();
    let in_flight = put_import_in_flight(
        &emulator,
        &datastore_id,
        &job_id,
        &instances,
        SystemTime::now() + HELD,
    );
    make_import_due(&emulator, "raw", &datastore_id, &job_id);

    for ((case, _), one) in rows.iter().zip(&in_flight) {
        let (_, (image_frame_id, _)) = one
            .frames
            .iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: expected the image set to hold one frame"));
        let served =
            get_image_frame(&emulator, &datastore_id, &one.image_set_id, image_frame_id).await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: expected HTTP 200 from GetImageFrame, got {served:?}"
        );
        assert_eq!(
            served.body_bytes, bytes,
            "case {case:?}: expected the bytes as they arrived, got {} bytes",
            served.body_bytes.len()
        );
        assert!(
            !is_jpeg2000_file(&served.body_bytes),
            "case {case:?}: expected no JPEG 2000 file where there is no geometry to write one"
        );
    }
}
