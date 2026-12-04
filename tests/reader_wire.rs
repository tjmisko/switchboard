use switchboard::reader_wire::{self, Kind, Message, Page};

const NOW: i64 = 1_800_000_000_000;

fn page() -> Page {
    Page {
        page: "/home/u/.cache/limpid/b2a07c4c/answer.md".into(),
        title: "Answer".into(),
        agent: "claude".into(),
        session: "b2a07c4c".into(),
    }
}

fn message(kind: Kind) -> Message {
    let window = if kind == Kind::Exit { 0 } else { 3 };
    Message {
        pid: 4242,
        window,
        at: NOW,
        kind,
    }
}

fn every_kind() -> Vec<Kind> {
    vec![
        Kind::Open,
        Kind::Close,
        Kind::Focus,
        Kind::Blur,
        Kind::Show(page()),
        Kind::Exit,
    ]
}

fn show_bytes() -> Vec<u8> {
    reader_wire::encode(&message(Kind::Show(page())))
}

#[test]
fn should_decode_every_kind_when_the_datagram_is_well_formed() {
    for kind in every_kind() {
        let sent = message(kind);
        let bytes = reader_wire::encode(&sent);
        assert_eq!(reader_wire::decode(&bytes, NOW), Ok(sent));
    }
}

#[test]
fn should_lay_out_the_header_as_the_format_says_when_encoding() {
    let bytes = reader_wire::encode(&message(Kind::Focus));
    assert_eq!(&bytes[..4], b"SBRD");
    assert_eq!(bytes[4], 1);
    assert_eq!(bytes[5], 3);
    assert_eq!(u32::from_le_bytes(bytes[8..12].try_into().unwrap()), 4242);
    assert_eq!(u32::from_le_bytes(bytes[12..16].try_into().unwrap()), 3);
    assert_eq!(i64::from_le_bytes(bytes[16..24].try_into().unwrap()), NOW);
    assert_eq!(bytes.len(), reader_wire::HEADER);
}

#[test]
fn should_keep_empty_strings_when_a_show_names_nothing() {
    let sent = message(Kind::Show(Page {
        page: String::new(),
        title: String::new(),
        agent: String::new(),
        session: String::new(),
    }));
    assert_eq!(
        reader_wire::decode(&reader_wire::encode(&sent), NOW),
        Ok(sent)
    );
}

#[test]
fn should_ignore_unknown_flag_bits_when_decoding() {
    let mut bytes = reader_wire::encode(&message(Kind::Blur));
    bytes[6] = 0xff;
    bytes[7] = 0x80;
    assert_eq!(reader_wire::decode(&bytes, NOW), Ok(message(Kind::Blur)));
}

#[test]
fn should_use_the_receive_time_when_the_header_time_is_far_off() {
    let mut sent = message(Kind::Open);
    sent.at = NOW - 10 * reader_wire::SKEW_MS;
    let got = reader_wire::decode(&reader_wire::encode(&sent), NOW).unwrap();
    assert_eq!(got.at, NOW);
}

#[test]
fn should_drop_a_truncated_header_when_it_is_shorter_than_24_bytes() {
    let bytes = reader_wire::encode(&message(Kind::Open));
    for len in 0..reader_wire::HEADER {
        assert!(reader_wire::decode(&bytes[..len], NOW).is_err(), "{len}");
    }
}

#[test]
fn should_drop_a_truncated_body_when_any_byte_of_a_show_is_missing() {
    let bytes = show_bytes();
    for len in reader_wire::HEADER..bytes.len() {
        assert!(reader_wire::decode(&bytes[..len], NOW).is_err(), "{len}");
    }
}

#[test]
fn should_drop_a_show_when_a_string_length_runs_past_the_end() {
    let mut bytes = show_bytes();
    let at = reader_wire::HEADER;
    let len = u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    bytes[at..at + 2].copy_from_slice(&(len + 1).to_le_bytes());
    assert!(reader_wire::decode(&bytes, NOW).is_err());
    bytes[at..at + 2].copy_from_slice(&u16::MAX.to_le_bytes());
    assert!(reader_wire::decode(&bytes, NOW).is_err());
}

#[test]
fn should_drop_a_datagram_when_the_magic_is_wrong() {
    for magic in [b"SBRd", b"XBRD", b"LMPD", b"\0\0\0\0"] {
        let mut bytes = reader_wire::encode(&message(Kind::Open));
        bytes[..4].copy_from_slice(magic);
        assert!(reader_wire::decode(&bytes, NOW).is_err());
    }
}

#[test]
fn should_drop_a_datagram_when_the_version_is_unknown() {
    for version in [0, 2, 255] {
        let mut bytes = reader_wire::encode(&message(Kind::Open));
        bytes[4] = version;
        assert!(reader_wire::decode(&bytes, NOW).is_err(), "{version}");
    }
}

#[test]
fn should_drop_a_datagram_when_the_kind_is_unknown() {
    for kind in [0, 7, 255] {
        let mut bytes = reader_wire::encode(&message(Kind::Open));
        bytes[5] = kind;
        assert!(reader_wire::decode(&bytes, NOW).is_err(), "{kind}");
    }
}

#[test]
fn should_drop_a_show_when_a_string_is_not_utf8() {
    let mut bytes = show_bytes();
    bytes[reader_wire::HEADER + 2] = 0xff;
    assert!(reader_wire::decode(&bytes, NOW).is_err());
}

#[test]
fn should_drop_a_datagram_when_bytes_trail_the_body() {
    for kind in every_kind() {
        let mut bytes = reader_wire::encode(&message(kind));
        bytes.push(0);
        assert!(reader_wire::decode(&bytes, NOW).is_err());
    }
}

#[test]
fn should_drop_a_datagram_when_the_pid_is_zero_or_past_i32() {
    for pid in [0u32, u32::MAX, 1 << 31] {
        let mut bytes = reader_wire::encode(&message(Kind::Open));
        bytes[8..12].copy_from_slice(&pid.to_le_bytes());
        assert!(reader_wire::decode(&bytes, NOW).is_err(), "{pid}");
    }
}

#[test]
fn should_drop_a_window_event_when_its_window_is_zero() {
    let mut sent = message(Kind::Focus);
    sent.window = 0;
    assert!(reader_wire::decode(&reader_wire::encode(&sent), NOW).is_err());
}

#[test]
fn should_cut_a_long_string_at_a_char_boundary_when_it_passes_the_limit() {
    let mut long = page();
    long.title = "é".repeat(200);
    let got = reader_wire::decode(&reader_wire::encode(&message(Kind::Show(long))), NOW).unwrap();
    let Kind::Show(got) = got.kind else { panic!() };
    assert_eq!(got.title, "é".repeat(128));
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

#[test]
fn should_never_panic_when_bytes_are_random_truncated_or_corrupted() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let seeds: Vec<Vec<u8>> = every_kind()
        .into_iter()
        .map(|kind| reader_wire::encode(&message(kind)))
        .collect();
    for _ in 0..20_000 {
        let mut bytes = match rng.below(3) {
            0 => {
                let len = rng.below(80);
                (0..len).map(|_| rng.next() as u8).collect()
            }
            1 => {
                let seed = &seeds[rng.below(seeds.len())];
                seed[..rng.below(seed.len() + 1)].to_vec()
            }
            _ => seeds[rng.below(seeds.len())].clone(),
        };
        if rng.below(2) == 0 && bytes.len() >= 4 {
            bytes[..4].copy_from_slice(b"SBRD");
        }
        for _ in 0..rng.below(4) {
            if bytes.is_empty() {
                break;
            }
            let at = rng.below(bytes.len());
            bytes[at] = rng.next() as u8;
        }
        if rng.below(4) == 0 {
            bytes.extend((0..rng.below(8)).map(|_| rng.next() as u8));
        }
        let _ = reader_wire::decode(&bytes, NOW);
        let _ = switchboard::report::dispatch(&bytes, NOW);
    }
}
