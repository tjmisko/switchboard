#![cfg(not(feature = "attention"))]

use switchboard::wire;

#[test]
fn should_reject_the_attention_tags_when_the_feature_is_off() {
    for tag in 20..=23u8 {
        let mut bytes = vec![1, tag];
        bytes.extend(5i64.to_le_bytes());
        bytes.extend(1i32.to_le_bytes());
        assert!(wire::decode(&bytes).is_err(), "tag {tag}");
    }
}

#[test]
fn should_accept_a_reader_line_when_the_feature_is_off() {
    let record =
        switchboard::config::resolve_record(Some("reader limpid limpid limpid\n"), None, None);
    assert!(record.is_ok());
}

#[test]
fn should_refuse_a_malformed_reader_line_when_the_feature_is_off() {
    assert!(switchboard::config::resolve_record(Some("reader limpid\n"), None, None).is_err());
}
