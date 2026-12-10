#![cfg(unix)]
mod common;

use std::{os::unix::net::UnixDatagram, time::Duration};
use switchboard::wire::{self, MAX_RECORD, RECEIVE_BUFFER};

fn receiver(dir: &std::path::Path) -> (UnixDatagram, std::path::PathBuf) {
    let path = dir.join("hooks.sock");
    let socket = UnixDatagram::bind(&path).unwrap();
    rustix::net::sockopt::set_socket_recv_buffer_size(&socket, RECEIVE_BUFFER).unwrap();
    (socket, path)
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = common::scratch(format!("switchboard-dgram-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn should_send_a_record_near_the_limit_when_the_default_datagram_cap_is_smaller() {
    let dir = scratch("large");
    let (socket, path) = receiver(&dir);
    let sender = wire::record_sender().unwrap();
    let record = vec![7u8; MAX_RECORD - 16];
    wire::send_record(&sender, &record, &path, Duration::from_secs(1)).unwrap();
    let mut buf = vec![0u8; MAX_RECORD + 1];
    assert_eq!(socket.recv(&mut buf).unwrap(), record.len());
}

#[test]
fn should_deliver_every_record_when_a_burst_outruns_the_reader() {
    let dir = scratch("burst");
    let (socket, path) = receiver(&dir);
    let count = 4000;
    let reader = std::thread::spawn(move || {
        let mut buf = vec![0u8; MAX_RECORD + 1];
        let mut seen = 0;
        while seen < count {
            socket.recv(&mut buf).unwrap();
            seen += 1;
            if seen % 100 == 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        seen
    });
    let sender = wire::record_sender().unwrap();
    let record = vec![1u8; 3000];
    for _ in 0..count {
        wire::send_record(&sender, &record, &path, Duration::from_secs(5)).unwrap();
    }
    assert_eq!(reader.join().unwrap(), count);
}
