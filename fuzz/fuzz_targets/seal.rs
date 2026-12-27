//! Fuzzes `stackbox::link::seal`: key/hello parsing, seal/open round trips and tamper checks.

#![no_main]

use libfuzzer_sys::fuzz_target;
use stackbox::link::seal::{Direction, HELLO, OVERHEAD, Opener, Sealer, read_hello};

fn direction(bit: bool) -> Direction {
    if bit {
        Direction::ToRelay
    } else {
        Direction::ToSwitch
    }
}

fn other_direction(direction: Direction) -> Direction {
    match direction {
        Direction::ToRelay => Direction::ToSwitch,
        Direction::ToSwitch => Direction::ToRelay,
    }
}

/// A valid 64 hex digit key derived from the fuzz input's first 32 bytes.
fn hex_key(data: &[u8]) -> String {
    (0..32)
        .map(|i| {
            let byte = data
                .get(i)
                .copied()
                .unwrap_or(0)
                .wrapping_add((i as u8).wrapping_mul(17));
            format!("{byte:02x}")
        })
        .collect()
}

fn hello_from(data: &[u8], offset: u8) -> [u8; HELLO] {
    let mut hello = [0u8; HELLO];
    for (i, byte) in hello.iter_mut().enumerate() {
        *byte = data
            .get(i)
            .copied()
            .unwrap_or(0)
            .wrapping_add(offset.wrapping_add((i as u8).wrapping_mul(7)));
    }
    hello
}

fuzz_target!(|data: &[u8]| {
    // Arbitrary key/hello input never panics.
    let lossy = String::from_utf8_lossy(data);
    let _ = Sealer::new(&lossy, Direction::ToRelay, hello_from(data, 0));
    let _ = Sealer::new(&lossy, Direction::ToSwitch, hello_from(data, 1));
    let _ = Opener::new(&lossy, Direction::ToRelay, hello_from(data, 2));
    let _ = Opener::new(&lossy, Direction::ToSwitch, hello_from(data, 3));

    // Arbitrary hello bytes never panic; only a 16-byte message is accepted.
    let _ = read_hello(data);
    for len in 0..=HELLO + 4 {
        if len <= data.len() {
            let _ = read_hello(&data[..len]);
        }
    }
    let valid_hello = hello_from(data, 3);
    assert_eq!(read_hello(&valid_hello).unwrap(), valid_hello);
    assert!(read_hello(&valid_hello[..HELLO - 1]).is_err());
    let mut too_long = valid_hello.to_vec();
    too_long.push(0);
    assert!(read_hello(&too_long).is_err());

    let key = hex_key(data);
    let peer = hello_from(data, 0);
    let dir = direction(data.first().copied().unwrap_or(0) & 1 == 1);
    let plain = data;

    // Structured round trip: seal output has fixed overhead and opens to the same plaintext.
    let mut sealer = Sealer::new(&key, dir, peer).expect("generated key is valid");
    let message = sealer.seal(plain).expect("sealing cannot fail");
    assert_eq!(message.len(), OVERHEAD + plain.len());
    let mut opener = Opener::new(&key, dir, peer).expect("generated key is valid");
    assert_eq!(opener.open(&message).expect("fresh message opens"), plain);
    // A replay is refused once the counter moved on.
    assert!(opener.open(&message).is_err());

    // A flipped bit anywhere in the ciphertext/tag fails authentication.
    for index in [32, message.len() - 1] {
        let mut tampered = message.clone();
        tampered[index] ^= 1;
        assert!(
            Opener::new(&key, dir, peer)
                .unwrap()
                .open(&tampered)
                .is_err()
        );
    }

    // Wrong direction, key and hello fail.
    assert!(
        Opener::new(&key, other_direction(dir), peer)
            .unwrap()
            .open(&message)
            .is_err()
    );
    let mut other_chars: Vec<char> = key.chars().collect();
    other_chars[0] = if other_chars[0] == '0' { '1' } else { '0' };
    let other_key: String = other_chars.into_iter().collect();
    assert_ne!(other_key, key);
    assert!(
        Opener::new(&other_key, dir, peer)
            .unwrap()
            .open(&message)
            .is_err()
    );
    let other_hello = hello_from(data, 9);
    assert_ne!(other_hello, peer);
    assert!(
        Opener::new(&key, dir, other_hello)
            .unwrap()
            .open(&message)
            .is_err()
    );

    // Truncated messages below the overhead are refused.
    for len in [0, 1, 8, OVERHEAD - 1] {
        assert!(
            Opener::new(&key, dir, peer)
                .unwrap()
                .open(&message[..len])
                .is_err()
        );
    }

    // Arbitrary bytes into open never panic, including a zeroed counter prefix so the
    // authentication path runs.
    let mut raw_opener = Opener::new(&key, Direction::ToRelay, peer).unwrap();
    let _ = raw_opener.open(data);
    let mut zero_counter = data.to_vec();
    if zero_counter.len() < 8 {
        zero_counter.resize(8, 0);
    }
    zero_counter[..8].fill(0);
    let mut raw_opener = Opener::new(&key, Direction::ToRelay, peer).unwrap();
    let _ = raw_opener.open(&zero_counter);
    let mut framed = vec![0u8; OVERHEAD];
    framed.extend_from_slice(data);
    framed[..8].fill(0);
    let mut raw_opener = Opener::new(&key, Direction::ToRelay, peer).unwrap();
    let _ = raw_opener.open(&framed);
});
