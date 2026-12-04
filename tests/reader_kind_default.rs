#![cfg(not(feature = "attention"))]

use switchboard::provider::{self, Datagram};

#[test]
fn should_ignore_a_limpid_datagram_when_attention_is_off() {
    let message = switchboard::reader_wire::Message {
        pid: 7,
        window: 1,
        at: 0,
        kind: switchboard::reader_wire::Kind::Focus,
    };
    let bytes = switchboard::reader_wire::encode(&message);
    assert!(matches!(
        provider::dispatch(&bytes, 0),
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
