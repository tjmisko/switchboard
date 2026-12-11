use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use switchboard::collector::{self, DROPPED, MALFORMED};
use switchboard::ipc::DatagramSender;
use switchboard::model::events::{Action, Event, EventKind, Hook, Usage};
use switchboard::{Harness, Process, process::ProcessKey, wire};
use tokio::sync::mpsc;

fn start(room: usize) -> (DatagramSender, mpsc::Receiver<Event>) {
    let (client, server) = switchboard::ipc::datagram_pair().unwrap();
    let (tx, rx) = mpsc::channel(room);
    tokio::spawn(collector::run(server, tx, mpsc::channel(16).0));
    (client, rx)
}

async fn send(client: &DatagramSender, kind: EventKind) {
    client
        .send(&wire::encode(&Event { at: 10, kind }).unwrap())
        .await
        .unwrap();
}

async fn receive(rx: &mut mpsc::Receiver<Event>) -> EventKind {
    tokio::time::timeout(Duration::from_secs(1), rx.recv())
        .await
        .unwrap()
        .unwrap()
        .kind
}

fn hook(session: &str) -> EventKind {
    EventKind::Hook(Hook {
        key: None,
        session: session.into(),
        writer: String::new(),
        correlation: None,
        action: Action::RunStart,
        user_input: false,
        label: None,
        tool: None,
        hint: false,
        model: None,
        provider: None,
        agent_type: None,
    })
}

fn usage(message: &str) -> EventKind {
    EventKind::Usage(Usage {
        at: 10,
        key: ProcessKey {
            pid: 42,
            starttime: 7,
            boot: 9,
        }
        .into(),
        session: "s".into(),
        message: message.into(),
        child: None,
        model: String::new(),
        provider: None,
        tokens: [1, 2, 3, 4],
        cost_micros: None,
    })
}

#[cfg_attr(
    windows,
    ignore = "WINDOWS-TODO(W2): ipc::datagram_pair is unsupported"
)]
#[tokio::test]
async fn should_count_a_process_detection_as_malformed_when_it_arrives_on_the_hooks_socket() {
    let (client, mut rx) = start(4);
    let process = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: None,
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 7,
        boot: 9,
        parent: None,
    };
    let before = MALFORMED.load(Relaxed);
    send(&client, EventKind::ProcessDetect(process)).await;
    send(&client, usage("after")).await;
    assert!(matches!(receive(&mut rx).await, EventKind::Usage(_)));
    assert_eq!(MALFORMED.load(Relaxed) - before, 1);
}

#[cfg_attr(
    windows,
    ignore = "WINDOWS-TODO(W2): ipc::datagram_pair is unsupported"
)]
#[tokio::test]
async fn should_drop_a_hook_when_the_queue_is_full() {
    let (client, mut rx) = start(1);
    let before = DROPPED.load(Relaxed);
    send(&client, hook("kept")).await;
    send(&client, hook("dropped")).await;
    tokio::time::timeout(Duration::from_secs(1), async {
        while DROPPED.load(Relaxed) == before {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(DROPPED.load(Relaxed) - before, 1);
    assert!(matches!(receive(&mut rx).await, EventKind::Hook(h) if h.session == "kept"));
    send(&client, hook("next")).await;
    assert!(matches!(receive(&mut rx).await, EventKind::Hook(h) if h.session == "next"));
}

#[cfg_attr(
    windows,
    ignore = "WINDOWS-TODO(W2): ipc::datagram_pair is unsupported"
)]
#[tokio::test]
async fn should_wait_for_room_when_a_usage_record_arrives_and_the_queue_is_full() {
    let (client, mut rx) = start(1);
    send(&client, usage("first")).await;
    send(&client, usage("second")).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(matches!(receive(&mut rx).await, EventKind::Usage(u) if u.message == "first"));
    assert!(matches!(receive(&mut rx).await, EventKind::Usage(u) if u.message == "second"));
}
