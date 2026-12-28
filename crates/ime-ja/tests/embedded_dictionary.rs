#![cfg(feature = "embedded-dictionary")]

use ime_ja::context::{Boundary, Limits, Node12, Workspace};
use ime_ja::context_model::{Model, ModelError, RAW_CONTEXT};

fn seal(image: &mut [u8]) {
    let at = image.len() - 4;
    let checksum = ime_dict::crc32(&image[..at]);
    image[at..].copy_from_slice(&checksum.to_le_bytes());
}

fn fixture(rank: bool) -> Vec<u8> {
    let pool = "か仮";
    let matrix = if rank {
        vec![0, 1, 0, 2, 3, 0, 128] // two row and column terms; cell 3 is blocked
    } else {
        vec![0, 2, 1, 128]
    };
    let mut bytes = Vec::from(*b"EDX1");
    bytes.extend([1, 0, 1, 0, 1, 0, 2, u8::from(rank)]);
    bytes.extend([0, 0, 1, 0, pool.len() as u8, 0, 0, 0, 0, 0, 0, 0]);
    bytes.extend([0, 0, 0, 3, 3, 0, 0, 3]);
    bytes.extend([0, 0, 0, 0, 5, 65, 16]);
    bytes.extend(pool.as_bytes());
    bytes.extend(matrix);
    bytes.extend([0; 4]);
    seal(&mut bytes);
    bytes
}

#[test]
fn reads_borrowed_asset_with_both_transitions() {
    for rank in [false, true] {
        let bytes = fixture(rank);
        let model = Model::open_embedded(&bytes).expect("fixture");
        let token = model.token(0).unwrap();
        assert_eq!(
            (
                token.reading,
                token.surface,
                token.left,
                token.right,
                token.flags
            ),
            ("か", "仮", 1, 1, 1)
        );
        assert_eq!(model.transition(0, 1), Some(256));
        assert_eq!(model.transition(1, 0), Some(128));
        assert_eq!(model.transition(1, 1), None);
        assert_eq!(model.transition(RAW_CONTEXT, 1), Some(0));
        let mut slots = [Node12::EMPTY; 16];
        let mut ends = [Boundary::EMPTY; 8];
        let mut path = [0; 8];
        let mut output = [0; 15];
        let mut work = Workspace::new(&mut slots, &mut ends, &mut path);
        assert_eq!(work.convert(model, "か", Limits::HOST).cost, Ok(389));
        assert_eq!(work.render(model, "か", &mut output), Some("仮"));
    }
}

#[test]
fn rejects_truncation_and_structural_errors_with_a_valid_crc() {
    let bytes = fixture(true);
    for end in 0..bytes.len() {
        assert!(Model::open_embedded(&bytes[..end]).is_err());
    }
    for (at, value) in [(24, 255), (37, 0), (34, 1), (49, 255)] {
        let mut corrupt = bytes.clone();
        corrupt[at] = value;
        assert_eq!(
            Model::open_embedded(&corrupt).err(),
            Some(ModelError::Integrity)
        );
        seal(&mut corrupt);
        assert!(Model::open_embedded(&corrupt).is_err());
    }
}
