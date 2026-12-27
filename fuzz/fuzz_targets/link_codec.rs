//! Fuzzes `stackbox::link` codecs, names, tokens, impairments and config parsing.

#![no_main]

use arbitrary::{Arbitrary, Unstructured};
use bytes::Bytes;
use libfuzzer_sys::fuzz_target;
use stackbox::link::{
    Config, Impair, MAX_FRAME, decode, decode_trunk, encode, encode_trunk, token_hash,
    validate_name,
};

const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

#[derive(Debug, Arbitrary)]
struct CodecInput {
    frames: Vec<Vec<u8>>,
    segment: Vec<u8>,
    name: Vec<u8>,
    token: Vec<u8>,
    impair_json: Vec<u8>,
    config_json: Vec<u8>,
    loss: f64,
    delay_ms: u64,
}

fn check_name(name: &str) {
    if validate_name(name).is_ok() {
        assert!(!name.is_empty());
        assert!(name.len() <= 160);
        for part in name.split('/') {
            assert!(!part.is_empty());
            assert!(
                part.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            );
        }
    }
}

/// Builds a valid 1..=160 character segment name from arbitrary bytes.
fn valid_name_from(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "a".to_owned();
    }
    let len = 1 + (usize::from(bytes[0]) % 160);
    let mut out = String::with_capacity(len);
    for i in 0..len {
        let byte = bytes[i % bytes.len()];
        if i % 8 == 7 && i + 1 < len {
            out.push('/');
        } else {
            out.push(ALPHABET[usize::from(byte) % ALPHABET.len()] as char);
        }
    }
    assert!(validate_name(&out).is_ok(), "generated segment is valid");
    out
}

fn check_impair(impair: Impair) {
    if impair.validate().is_ok() {
        assert!((0.0..=1.0).contains(&impair.loss));
        assert!(impair.delay_ms <= 10_000);
    }
}

fn check_config(bytes: &[u8]) {
    if let Ok(config) = serde_json::from_slice::<Config>(bytes) {
        let encoded = serde_json::to_vec(&config).expect("config serializes");
        let back: Config = serde_json::from_slice(&encoded).expect("config parses back");
        assert_eq!(config, back);
    }
}

fuzz_target!(|data: &[u8]| {
    // Fully arbitrary bytes into both decoders: no panic, and any accepted message is
    // structurally valid and re-encodes to the same bytes.
    let raw = Bytes::copy_from_slice(data);
    if let Ok(frames) = decode(&raw) {
        assert_eq!(
            frames.iter().map(|frame| frame.len() + 2).sum::<usize>(),
            raw.len()
        );
        let mut reencoded = Vec::new();
        for frame in &frames {
            encode(&mut reencoded, frame);
        }
        assert_eq!(reencoded, data);
    }
    if let Ok((segment, frames)) = decode_trunk(&raw) {
        assert!(validate_name(segment).is_ok());
        assert!(!segment.is_empty());
        assert!(segment.len() <= 160);
        assert_eq!(
            frames.iter().map(|frame| frame.len() + 2).sum::<usize>(),
            raw.len() - (1 + segment.len())
        );
        let mut reencoded = Vec::new();
        encode_trunk(&mut reencoded, segment);
        for frame in &frames {
            encode(&mut reencoded, frame);
        }
        assert_eq!(reencoded, data);
    }

    // Arbitrary strings for names and tokens.
    let lossy = String::from_utf8_lossy(data);
    check_name(&lossy);
    let token = String::from_utf8_lossy(data);
    let hash = token_hash(&token);
    assert_eq!(hash, token_hash(&token));
    assert_eq!(hash.len(), 64);
    assert!(
        hash.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );

    // Arbitrary JSON into Impair and Config.
    if let Ok(impair) = serde_json::from_slice::<Impair>(data) {
        check_impair(impair);
    }
    check_config(data);

    // Structured input: contract-bounded frames and segments go through encode/decode and
    // encode_trunk/decode_trunk round trips.
    let mut unstructured = Unstructured::new(data);
    if let Ok(input) = CodecInput::arbitrary(&mut unstructured) {
        check_name(&String::from_utf8_lossy(&input.name));
        check_impair(Impair {
            delay_ms: input.delay_ms,
            loss: input.loss,
        });
        if let Ok(impair) = serde_json::from_slice::<Impair>(&input.impair_json) {
            check_impair(impair);
        }
        check_config(&input.config_json);

        let token = String::from_utf8_lossy(&input.token);
        let hash = token_hash(&token);
        assert_eq!(hash, token_hash(&token));
        assert_eq!(hash.len(), 64);

        let frames: Vec<&[u8]> = input
            .frames
            .iter()
            .filter(|frame| frame.len() <= MAX_FRAME)
            .map(Vec::as_slice)
            .collect();

        let mut buf = Vec::new();
        for frame in &frames {
            encode(&mut buf, frame);
        }
        let message = Bytes::from(buf);
        let decoded = decode(&message).expect("encoded frames decode");
        assert_eq!(decoded.len(), frames.len());
        for (got, expected) in decoded.iter().zip(&frames) {
            assert_eq!(got.as_ref(), *expected);
        }

        let segment = valid_name_from(&input.segment);
        let mut trunk = Vec::new();
        encode_trunk(&mut trunk, &segment);
        for frame in &frames {
            encode(&mut trunk, frame);
        }
        let trunk = Bytes::from(trunk);
        let (got_segment, got_frames) = decode_trunk(&trunk).expect("encoded trunk decodes");
        assert_eq!(got_segment, segment.as_str());
        assert_eq!(got_frames.len(), frames.len());
        for (got, expected) in got_frames.iter().zip(&frames) {
            assert_eq!(got.as_ref(), *expected);
        }
    }
});
