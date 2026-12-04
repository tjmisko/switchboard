//! Decodes a reader's lifecycle datagrams, which describe reader windows.

pub const MAGIC: &[u8; 4] = b"SBRD";
pub const VERSION: u8 = 1;
pub const HEADER: usize = 24;
pub const SKEW_MS: i64 = 60_000;

const PAGE_MAX: usize = 1024;
const TITLE_MAX: usize = 256;
const AGENT_MAX: usize = 64;
const SESSION_MAX: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub page: String,
    pub title: String,
    pub agent: String,
    pub session: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Open,
    Close,
    Focus,
    Blur,
    Show(Page),
    Exit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub pid: i32,
    pub window: u32,
    pub at: i64,
    pub kind: Kind,
}

struct Body<'a>(&'a [u8]);

impl Body<'_> {
    fn text(&mut self, max: usize) -> Result<String, &'static str> {
        let len = self.0.get(..2).ok_or("truncated body")?;
        let len = u16::from_le_bytes([len[0], len[1]]) as usize;
        let bytes = self.0.get(2..2 + len).ok_or("string past end")?;
        self.0 = &self.0[2 + len..];
        let text = std::str::from_utf8(bytes).map_err(|_| "not utf-8")?;
        Ok(capped(text, max).to_owned())
    }
}

fn capped(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn word<const N: usize>(bytes: &[u8], at: usize) -> [u8; N] {
    bytes[at..at + N].try_into().unwrap()
}

pub fn decode(bytes: &[u8], now: i64) -> Result<Message, &'static str> {
    if bytes.len() < HEADER {
        return Err("truncated header");
    }
    if &bytes[..4] != MAGIC {
        return Err("bad magic");
    }
    if bytes[4] != VERSION {
        return Err("unsupported version");
    }
    let pid = u32::from_le_bytes(word(bytes, 8));
    let pid = i32::try_from(pid)
        .ok()
        .filter(|pid| *pid > 0)
        .ok_or("bad pid")?;
    let window = u32::from_le_bytes(word(bytes, 12));
    let at = i64::from_le_bytes(word(bytes, 16));
    let at = if at.abs_diff(now) <= SKEW_MS as u64 {
        at
    } else {
        now
    };
    let mut body = Body(&bytes[HEADER..]);
    let kind = match bytes[5] {
        1 => Kind::Open,
        2 => Kind::Close,
        3 => Kind::Focus,
        4 => Kind::Blur,
        5 => Kind::Show(Page {
            page: body.text(PAGE_MAX)?,
            title: body.text(TITLE_MAX)?,
            agent: body.text(AGENT_MAX)?,
            session: body.text(SESSION_MAX)?,
        }),
        6 => Kind::Exit,
        _ => return Err("bad kind"),
    };
    if !body.0.is_empty() {
        return Err("trailing bytes");
    }
    if window == 0 && kind != Kind::Exit {
        return Err("bad window");
    }
    Ok(Message {
        pid,
        window,
        at,
        kind,
    })
}

pub fn encode(message: &Message) -> Vec<u8> {
    let kind = match message.kind {
        Kind::Open => 1,
        Kind::Close => 2,
        Kind::Focus => 3,
        Kind::Blur => 4,
        Kind::Show(_) => 5,
        Kind::Exit => 6,
    };
    let mut out = Vec::with_capacity(HEADER);
    out.extend(MAGIC);
    out.extend([VERSION, kind, 0, 0]);
    out.extend((message.pid as u32).to_le_bytes());
    out.extend(message.window.to_le_bytes());
    out.extend(message.at.to_le_bytes());
    if let Kind::Show(page) = &message.kind {
        for text in [&page.page, &page.title, &page.agent, &page.session] {
            out.extend((text.len() as u16).to_le_bytes());
            out.extend(text.as_bytes());
        }
    }
    out
}
