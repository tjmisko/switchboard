#![cfg(not(feature = "attention"))]

use switchboard::provider::{self, Datagram};

#[test]
fn should_ignore_a_reader_datagram_when_attention_is_off() {
    let bytes = br#"{"v":1,"kind":"reader","reader":"limpid","event":"close"}"#;
    assert!(matches!(
        provider::dispatch(bytes, 0),
        Ok(Datagram::Ignored)
    ));
}

#[test]
fn should_keep_parsing_provider_datagrams_when_they_have_no_kind_and_attention_is_off() {
    let bytes = br#"{"v":1,"source":"aider","session_id":"one","event":"RunStart"}"#;
    assert!(matches!(
        provider::dispatch(bytes, 0),
        Ok(Datagram::Provider(_))
    ));
}
