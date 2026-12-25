//! Text between X11's `STRING`, which ICCCM 2.6.2 defines as Latin-1, and the UTF-8 of the rest of
//! the desktop, in the pieces a transfer moves (`bridge.rs`).

/// What stands for a character that Latin-1 lacks, as Qt writes it: ICCCM names no way to say it,
/// and a transfer has begun before its last character is read, so that it cannot be refused.
const UNKNOWN: u8 = b'?';

/// `text`, in Latin-1, as UTF-8.
pub(super) fn to_utf8(text: Vec<u8>) -> Vec<u8> {
    if text.is_ascii() {
        return text;
    }
    text.into_iter()
        .map(char::from)
        .collect::<String>()
        .into_bytes()
}

/// Turns UTF-8 that comes in pieces, cut anywhere, into Latin-1.
#[derive(Debug, Default)]
pub(super) struct FromUtf8 {
    /// The first bytes of a character that the last piece cut: 3 at most.
    cut: Vec<u8>,
}

impl FromUtf8 {
    /// Puts `piece` after the text in `latin1`: a character Latin-1 lacks as [`UNKNOWN`], and a
    /// byte that is no UTF-8 as it is, which text already in Latin-1 is made of.
    pub(super) fn push(&mut self, piece: &[u8], latin1: &mut Vec<u8>) {
        let mut text = std::mem::take(&mut self.cut);
        text.extend_from_slice(piece);
        let mut chunks = text.utf8_chunks().peekable();
        while let Some(chunk) = chunks.next() {
            latin1.extend(
                chunk
                    .valid()
                    .chars()
                    .map(|character| u8::try_from(character).unwrap_or(UNKNOWN)),
            );
            if chunks.peek().is_none() && is_cut(chunk.invalid()) {
                self.cut = chunk.invalid().to_vec();
            } else {
                latin1.extend_from_slice(chunk.invalid());
            }
        }
    }

    /// The text ended: a character still cut goes as its bytes.
    pub(super) fn finish(&mut self, latin1: &mut Vec<u8>) {
        latin1.append(&mut self.cut);
    }
}

/// Whether `bytes`, no whole character, are the start of one.
fn is_cut(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_err_and(|error| error.error_len().is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` turned to Latin-1 in pieces of `size` bytes.
    fn in_pieces(text: &[u8], size: usize) -> Vec<u8> {
        let mut from = FromUtf8::default();
        let mut latin1 = Vec::new();
        for piece in text.chunks(size) {
            from.push(piece, &mut latin1);
            assert!(from.cut.len() <= 3, "{:?}", from.cut);
        }
        from.finish(&mut latin1);
        latin1
    }

    #[test]
    fn utf8_becomes_latin1_wherever_its_pieces_are_cut() {
        let text = "déjà vu, 10 €, ユナ 🌙 ÿ\n".as_bytes();
        for size in 1..=text.len() {
            assert_eq!(
                in_pieces(text, size),
                b"d\xE9j\xE0 vu, 10 ?, ?? ? \xFF\n",
                "in pieces of {size}"
            );
        }
        assert!(in_pieces(b"", 1).is_empty());
    }

    #[test]
    fn bytes_that_are_no_utf8_stay_as_they_are() {
        // Text already in Latin-1, a character cut at the end, and bytes UTF-8 never holds.
        for text in [&b"d\xE9j\xE0 vu"[..], b"caf\xC3", b"\xFF\xFE", b"\xE3\x83"] {
            for size in 1..=text.len() {
                assert_eq!(in_pieces(text, size), text, "in pieces of {size}");
            }
        }
    }

    #[test]
    fn latin1_becomes_utf8_and_comes_back() {
        let every_byte: Vec<u8> = (0..=255).collect();
        let utf8 = to_utf8(every_byte.clone());
        assert_eq!(
            std::str::from_utf8(&utf8).expect("UTF-8").chars().count(),
            256
        );
        assert_eq!(in_pieces(&utf8, 7), every_byte);
        assert_eq!(to_utf8(b"plain".to_vec()), b"plain");
    }
}
