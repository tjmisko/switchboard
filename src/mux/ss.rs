//! The unix socket table from `ss`, with peer inodes.

use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SockState {
    Listen,
    Estab,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnixSocket {
    pub inode: u64,
    pub peer: u64,
    pub state: SockState,
    pub name: String,
}

pub fn parse_ss(text: &str) -> Vec<UnixSocket> {
    let mut out = Vec::new();
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let [netid, state, _, _, local, local_inode, _, peer_inode] = words[..] else {
            continue;
        };
        let (Ok(inode), Ok(peer)) = (local_inode.parse(), peer_inode.parse()) else {
            continue;
        };
        if netid != "u_str" {
            continue;
        }
        out.push(UnixSocket {
            inode,
            peer,
            state: match state {
                "LISTEN" => SockState::Listen,
                "ESTAB" => SockState::Estab,
                _ => SockState::Other,
            },
            name: if local == "*" {
                "".into()
            } else {
                local.into()
            },
        });
    }
    out
}

pub async fn table() -> io::Result<Vec<UnixSocket>> {
    let out = crate::terminal::command("ss", &["-xanH"]).await?;
    Ok(parse_ss(&String::from_utf8_lossy(&out)))
}
