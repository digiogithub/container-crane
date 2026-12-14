//! ANSI escape sequence stripping.

const ESC: char = '\u{1b}';
const BEL: char = '\u{7}';

/// Returns `true` when `s` contains no escape character, so callers can skip [`strip`].
pub fn is_plain(s: &str) -> bool {
    !s.contains(ESC)
}

/// Removes ANSI/VT escape sequences (CSI, OSC, two-byte escapes) from `s`.
///
/// Unterminated sequences at the end of the input are dropped.
pub fn strip(s: &str) -> String {
    if is_plain(s) {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != ESC {
            out.push(c);
            continue;
        }
        match chars.next() {
            // CSI: ESC [ params/intermediates final-byte (0x40..=0x7e)
            Some('[') => {
                for c in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&c) {
                        break;
                    }
                }
            }
            // OSC / DCS / SOS / PM / APC: terminated by BEL or ST (ESC \)
            Some(']' | 'P' | 'X' | '^' | '_') => {
                while let Some(c) = chars.next() {
                    if c == BEL {
                        break;
                    }
                    if c == ESC && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            // Character set selection: ESC ( B and friends take one more byte.
            Some('(' | ')' | '*' | '+') => {
                chars.next();
            }
            // Any other two-byte escape (ESC c, ESC =, ESC 7 ...).
            Some(_) | None => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_sgr_colours() {
        assert_eq!(strip("\x1b[31mERROR\x1b[0m boom"), "ERROR boom");
        assert_eq!(strip("\x1b[1;38;5;208mx\x1b[m"), "x");
    }

    #[test]
    fn strips_osc_hyperlinks_and_titles() {
        assert_eq!(strip("\x1b]8;;http://x\x1b\\link\x1b]8;;\x1b\\"), "link");
        assert_eq!(strip("\x1b]0;title\x07text"), "text");
    }

    #[test]
    fn strips_charset_and_short_escapes() {
        assert_eq!(strip("\x1b(Bab\x1b=c"), "abc");
    }

    #[test]
    fn keeps_plain_text_and_unicode() {
        assert_eq!(strip("héllo ✓"), "héllo ✓");
        assert_eq!(strip("tail \x1b["), "tail ");
    }
}
