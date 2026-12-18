//! Model paketi zarfının sınırları, bozulma reddi ve paket kimliği doğrulamasının sentetik testleri.

use naso_contracts::{MODEL_KEYS_SCHEMA_VERSION, PackageIdentity};
use naso_license::{
    ModelCryptoError, generate_content_key, generate_key_id, open_model, parse_header, seal_model,
};
use zeroize::Zeroizing;

const HEADER: usize = 56;
const CHUNK: usize = 65_536;

fn identity() -> PackageIdentity {
    PackageIdentity {
        name: "sentetik-model".into(),
        version: "1.0_test-2".into(),
        key_id: "0123456789abcdef0123456789abcdef".into(),
        cipher_sha256: None,
    }
}

fn seal(bytes: &[u8]) -> Vec<u8> {
    let mut envelope = Vec::new();
    assert!(
        seal_model(
            bytes,
            bytes.len() as u64,
            &mut envelope,
            &identity(),
            &Zeroizing::new([7; 32])
        )
        .is_ok()
    );
    envelope
}

fn rejected(envelope: &[u8], id: &PackageIdentity, key: &Zeroizing<[u8; 32]>) {
    assert!(matches!(
        open_model(envelope, id, key),
        Err(ModelCryptoError::Authentication | ModelCryptoError::Format)
    ));
}

#[test]
fn chunk_roundtrip_boundaries() {
    for length in [1, 65535, 65536, 65537, 131072] {
        let bytes: Vec<u8> = (0..length).map(|i| (i % 251) as u8).collect();
        let envelope = seal(&bytes);
        let result = open_model(&envelope, &identity(), &Zeroizing::new([7; 32])).unwrap();
        assert!(result.as_slice() == bytes);
        assert_eq!(
            envelope.len(),
            HEADER + length + length.div_ceil(CHUNK) * 21
        );
    }
}

#[test]
fn ciphertext_does_not_contain_plaintext() {
    let marker = b"SENTETIK_BENZERSIZ_ISARET_012345";
    assert_eq!(marker.len(), 32);
    let mut bytes = vec![0; CHUNK + 20];
    bytes[123..155].copy_from_slice(marker);
    let envelope = seal(&bytes);
    assert!(!envelope.windows(marker.len()).any(|v| v == marker));
}

#[test]
fn truncation_reorder_wrong_key_wrong_package_rejected() {
    let envelope = seal(&vec![42; CHUNK * 2]);
    let key = Zeroizing::new([7; 32]);
    let id = identity();
    rejected(&envelope[..envelope.len() - 1], &id, &key);
    rejected(&envelope[..HEADER + CHUNK + 21], &id, &key);
    let mut reordered = envelope[..HEADER].to_vec();
    reordered.extend_from_slice(&envelope[HEADER + CHUNK + 21..]);
    reordered.extend_from_slice(&envelope[HEADER..HEADER + CHUNK + 21]);
    rejected(&reordered, &id, &key);
    // Son bayrakları yerinde bırakınca da sayaç bağlamı sıralamayı korur.
    reordered[HEADER + 4] = 0;
    reordered[HEADER + CHUNK + 21 + 4] = 1;
    rejected(&reordered, &id, &key);
    for offset in [
        0,
        8,
        10,
        12,
        16,
        40,
        HEADER,
        HEADER + 4,
        HEADER + 5,
        envelope.len() - 1,
    ] {
        let mut changed = envelope.clone();
        changed[offset] ^= 1;
        rejected(&changed, &id, &key);
    }
    rejected(&envelope, &id, &Zeroizing::new([8; 32]));
    for field in ["name", "version", "key_id"] {
        let mut other = id.clone();
        match field {
            "name" => other.name.push('x'),
            "version" => other.version.push('x'),
            _ => other.key_id = "f".repeat(32),
        }
        rejected(&envelope, &other, &key);
    }
}

#[test]
fn trailing_bytes_and_empty_rejected() {
    let key = Zeroizing::new([7; 32]);
    let mut envelope = seal(&[1]);
    envelope.push(0);
    rejected(&envelope, &identity(), &key);
    rejected(&[], &identity(), &key);
    for (input, length) in [(&[][..], 0), (&[1][..], 2), (&[1, 2][..], 1)] {
        assert!(matches!(
            seal_model(input, length, Vec::new(), &identity(), &key),
            Err(ModelCryptoError::Format)
        ));
    }
    let mut empty = seal(&[1]);
    empty[16..24].copy_from_slice(&0_u64.to_le_bytes());
    rejected(&empty, &identity(), &key);
}

#[test]
fn header_parse_roundtrip() {
    let envelope = seal(&vec![1; CHUNK + 1]);
    let header = parse_header(&envelope).unwrap();
    assert_eq!(header.key_id, identity().key_id);
    assert_eq!(header.plain_len, (CHUNK + 1) as u64);
    assert_eq!(header.chunk_size, CHUNK as u32);
    assert_eq!(parse_header(&envelope[..HEADER]).unwrap(), header);
    assert_eq!(&envelope[..16], b"NASOMPK1\x01\x00\x01\x00\x00\x00\x01\x00");
    for end in 0..HEADER {
        assert!(parse_header(&envelope[..end]).is_err());
    }
    let key = generate_content_key().unwrap();
    let mut id = identity();
    id.key_id = generate_key_id().unwrap();
    assert!(id.validate().is_ok());
    let mut generated = Vec::new();
    assert!(seal_model(&[1][..], 1, &mut generated, &id, &key).is_ok());
    assert!(open_model(&generated, &id, &key).is_ok());
}

#[test]
fn oversize_declared_length_rejected_before_allocation() {
    let mut envelope = seal(&[1]);
    let key = Zeroizing::new([7; 32]);
    for length in [512 * 1024 * 1024 + 1, u64::MAX] {
        envelope[16..24].copy_from_slice(&length.to_le_bytes());
        assert!(matches!(
            open_model(&envelope[..HEADER], &identity(), &key),
            Err(ModelCryptoError::Limit)
        ));
        assert!(matches!(
            seal_model(std::io::empty(), length, Vec::new(), &identity(), &key),
            Err(ModelCryptoError::Limit)
        ));
    }
}

#[test]
fn package_identity_validation_and_serde() {
    assert_eq!(MODEL_KEYS_SCHEMA_VERSION, 1);
    let id = identity();
    assert!(id.validate().is_ok());
    assert_eq!(
        serde_json::from_slice::<PackageIdentity>(&serde_json::to_vec(&id).unwrap()).unwrap(),
        id
    );
    let mut json = serde_json::to_value(&id).unwrap();
    json["unknown"] = true.into();
    assert!(serde_json::from_value::<PackageIdentity>(json).is_err());
    for invalid in [
        "", ".hidden", "-a", "a.", "a/b", "a\\b", "a:b", "a b", "ç", "CON", "nul.onnx", "CoM1.x",
        "lpt9",
    ] {
        for field in ["name", "version"] {
            let mut changed = id.clone();
            if field == "name" {
                changed.name = invalid.into();
            } else {
                changed.version = invalid.into();
            }
            assert!(changed.validate().is_err());
        }
    }
    for invalid in [
        "a".repeat(31),
        "a".repeat(33),
        "A".repeat(32),
        "g".repeat(32),
    ] {
        let mut changed = id.clone();
        changed.key_id = invalid;
        assert!(changed.validate().is_err());
    }
    for hash in [
        "a".repeat(64),
        "A".repeat(64),
        "a".repeat(63),
        "g".repeat(64),
    ] {
        let mut changed = id.clone();
        changed.cipher_sha256 = Some(hash.clone());
        assert_eq!(changed.validate().is_ok(), hash == "a".repeat(64));
    }
}
