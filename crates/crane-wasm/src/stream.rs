//! Decoding of streamed log bytes before they reach the [`LogBuffer`](crate::logs::LogBuffer).
//!
//! Docker's `GET /containers/{id}/logs` (and attach) multiplexes stdout and stderr
//! into frames when the container has no TTY: an 8-byte header
//! `[stream, 0, 0, 0, size_be32]` followed by `size` payload bytes. With a TTY the
//! stream is raw. Frames and UTF-8 sequences may be split across network chunks, so
//! the decoder keeps both a partial frame and an incomplete UTF-8 tail between calls.

/// How the input is framed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing {
    /// Decide from the first bytes (multiplexed when they look like a frame header).
    Auto,
    /// Plain bytes (TTY containers, Kubernetes logs).
    Raw,
    /// Docker 8-byte frame headers.
    Multiplexed,
}

impl Framing {
    /// Parses `auto`, `raw` or `docker`/`multiplexed`; unknown names mean [`Framing::Auto`].
    pub fn parse(name: &str) -> Framing {
        match name {
            "raw" => Framing::Raw,
            "docker" | "multiplexed" => Framing::Multiplexed,
            _ => Framing::Auto,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Framing::Auto => "auto",
            Framing::Raw => "raw",
            Framing::Multiplexed => "docker",
        }
    }
}

const HEADER_LEN: usize = 8;

/// Incremental decoder from streamed bytes to text.
#[derive(Debug)]
pub struct StreamDecoder {
    framing: Framing,
    /// Undecoded input: a partial frame (multiplexed) or bytes held while detecting (auto).
    pending: Vec<u8>,
    /// Incomplete UTF-8 sequence carried to the next chunk.
    utf8_tail: Vec<u8>,
    frames: u64,
}

impl StreamDecoder {
    pub fn new(framing: Framing) -> Self {
        StreamDecoder { framing, pending: Vec::new(), utf8_tail: Vec::new(), frames: 0 }
    }

    /// The framing in use (no longer [`Framing::Auto`] once detected).
    pub fn framing(&self) -> Framing {
        self.framing
    }

    /// Number of complete multiplexed frames decoded so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Decodes a chunk; returns the text that is complete so far.
    pub fn push(&mut self, input: &[u8]) -> String {
        let payload = self.deframe(input);
        self.decode_utf8(&payload, false)
    }

    /// Ends the stream: returns anything held back (a partial frame's bytes are
    /// dropped; an incomplete UTF-8 sequence becomes U+FFFD).
    pub fn finish(&mut self) -> String {
        let rest = match self.framing {
            Framing::Multiplexed => Vec::new(),
            Framing::Auto | Framing::Raw => std::mem::take(&mut self.pending),
        };
        self.pending.clear();
        self.decode_utf8(&rest, true)
    }

    fn deframe(&mut self, input: &[u8]) -> Vec<u8> {
        if self.framing == Framing::Raw && self.pending.is_empty() {
            return input.to_vec();
        }
        self.pending.extend_from_slice(input);
        if self.framing == Framing::Auto {
            match detect(&self.pending) {
                Some(f) => self.framing = f,
                None => return Vec::new(),
            }
        }
        if self.framing == Framing::Raw {
            return std::mem::take(&mut self.pending);
        }
        let mut out = Vec::with_capacity(self.pending.len());
        let mut pos = 0;
        while self.pending.len() - pos >= HEADER_LEN {
            let header = &self.pending[pos..pos + HEADER_LEN];
            let size = u32::from_be_bytes([header[4], header[5], header[6], header[7]]) as usize;
            let end = pos + HEADER_LEN + size;
            if end > self.pending.len() {
                break;
            }
            out.extend_from_slice(&self.pending[pos + HEADER_LEN..end]);
            self.frames += 1;
            pos = end;
        }
        self.pending.drain(..pos);
        out
    }

    fn decode_utf8(&mut self, bytes: &[u8], last: bool) -> String {
        let mut data = std::mem::take(&mut self.utf8_tail);
        data.extend_from_slice(bytes);
        let mut out = String::with_capacity(data.len());
        let mut rest = &data[..];
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    out.push_str(s);
                    break;
                }
                Err(e) => {
                    let (valid, after) = rest.split_at(e.valid_up_to());
                    out.push_str(&String::from_utf8_lossy(valid));
                    match e.error_len() {
                        Some(n) => {
                            out.push('\u{FFFD}');
                            rest = &after[n..];
                        }
                        None if last => {
                            out.push('\u{FFFD}');
                            break;
                        }
                        None => {
                            self.utf8_tail = after.to_vec();
                            break;
                        }
                    }
                }
            }
        }
        out
    }
}

/// Decides the framing from the first bytes, or `None` when more bytes are needed.
fn detect(head: &[u8]) -> Option<Framing> {
    let first = *head.first()?;
    if first > 2 {
        return Some(Framing::Raw);
    }
    for (i, b) in head.iter().enumerate().take(4).skip(1) {
        if *b != 0 {
            return Some(Framing::Raw);
        }
        if i == 3 {
            return Some(Framing::Multiplexed);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(stream: u8, payload: &[u8]) -> Vec<u8> {
        let mut f = vec![stream, 0, 0, 0];
        f.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        f.extend_from_slice(payload);
        f
    }

    #[test]
    fn decodes_whole_frames() {
        let mut d = StreamDecoder::new(Framing::Multiplexed);
        let mut input = frame(1, b"hello\n");
        input.extend(frame(2, b"oops\n"));
        assert_eq!(d.push(&input), "hello\noops\n");
        assert_eq!(d.frames(), 2);
    }

    #[test]
    fn decodes_frames_split_at_every_byte() {
        let mut input = frame(1, b"line one\n");
        input.extend(frame(2, "ünïcode ✓\n".as_bytes()));
        input.extend(frame(1, b""));
        input.extend(frame(1, b"tail"));
        let mut d = StreamDecoder::new(Framing::Multiplexed);
        let mut out = String::new();
        for b in &input {
            out.push_str(&d.push(std::slice::from_ref(b)));
        }
        out.push_str(&d.finish());
        assert_eq!(out, "line one\nünïcode ✓\ntail");
        assert_eq!(d.frames(), 4);
    }

    #[test]
    fn utf8_split_across_frames() {
        let bytes = "€".as_bytes();
        let mut d = StreamDecoder::new(Framing::Multiplexed);
        let mut input = frame(1, &bytes[..1]);
        input.extend(frame(1, &bytes[1..]));
        assert_eq!(d.push(&input), "€");
    }

    #[test]
    fn raw_passes_through_and_handles_invalid_utf8() {
        let mut d = StreamDecoder::new(Framing::Raw);
        assert_eq!(d.push(b"a\xffb\n"), "a\u{FFFD}b\n");
        assert_eq!(d.push(&[0xE2, 0x82]), "");
        assert_eq!(d.push(&[0xAC, b'\n']), "€\n");
        assert_eq!(d.push(&[0xE2]), "");
        assert_eq!(d.finish(), "\u{FFFD}");
    }

    #[test]
    fn auto_detects_multiplexed() {
        let mut d = StreamDecoder::new(Framing::Auto);
        let input = frame(1, b"x\n");
        assert_eq!(d.push(&input[..2]), "");
        assert_eq!(d.framing(), Framing::Auto);
        assert_eq!(d.push(&input[2..]), "x\n");
        assert_eq!(d.framing(), Framing::Multiplexed);
    }

    #[test]
    fn auto_detects_raw() {
        let mut d = StreamDecoder::new(Framing::Auto);
        assert_eq!(d.push(b"2024-01-01 hello\n"), "2024-01-01 hello\n");
        assert_eq!(d.framing(), Framing::Raw);
        let mut d = StreamDecoder::new(Framing::Auto);
        assert_eq!(d.push(&[1, 7]), "\u{1}\u{7}");
        assert_eq!(d.framing(), Framing::Raw);
    }

    #[test]
    fn auto_flushes_short_raw_input_on_finish() {
        let mut d = StreamDecoder::new(Framing::Auto);
        assert_eq!(d.push(&[0]), "");
        assert_eq!(d.finish(), "\u{0}");
    }

    #[test]
    fn partial_frame_is_dropped_on_finish() {
        let mut d = StreamDecoder::new(Framing::Multiplexed);
        let input = frame(1, b"incomplete");
        assert_eq!(d.push(&input[..10]), "");
        assert_eq!(d.finish(), "");
    }

    #[test]
    fn framing_names() {
        assert_eq!(Framing::parse("docker"), Framing::Multiplexed);
        assert_eq!(Framing::parse("raw"), Framing::Raw);
        assert_eq!(Framing::parse("?"), Framing::Auto);
        assert_eq!(Framing::Multiplexed.as_str(), "docker");
    }
}
