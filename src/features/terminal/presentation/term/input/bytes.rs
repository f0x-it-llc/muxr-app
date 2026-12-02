//! What each key and paste sends, and the key bar's keys. Typed text is rewritten only `\n` to
//! CR; a paste goes through `paste_bytes`' sanitising instead.

use frust::authoring::{Modifiers, NamedKey};

use super::latch::{LatchState, Modifier, ModifierLatch};

/// DEL (`^?`), not BS: what xterm and the `stty erase` default send.
pub const BACKSPACE_BYTE: u8 = 0x7f;

/// CR, not LF: the line discipline turns it into the newline the program reads.
pub const ENTER_BYTE: u8 = 0x0d;

pub const ESC: &[u8] = b"\x1b";
pub const TAB: &[u8] = b"\t";
pub const ARROW_UP: &[u8] = b"\x1b[A";
pub const ARROW_DOWN: &[u8] = b"\x1b[B";
pub const ARROW_RIGHT: &[u8] = b"\x1b[C";
pub const ARROW_LEFT: &[u8] = b"\x1b[D";
pub const PAGE_UP: &[u8] = b"\x1b[5~";
pub const PAGE_DOWN: &[u8] = b"\x1b[6~";
pub const FORWARD_DELETE: &[u8] = b"\x1b[3~";
/// Normal (non-application) cursor mode, which a fresh session is in.
pub const HOME: &[u8] = b"\x1b[H";
pub const END: &[u8] = b"\x1b[F";
pub const INSERT: &[u8] = b"\x1b[2~";
pub const TILDE: &[u8] = b"~";
pub const PIPE: &[u8] = b"|";

/// `CBT`, what Shift+Tab sends.
pub const BACK_TAB: &[u8] = b"\x1b[Z";
/// xterm's `1;2` parameters: default count 1, modifier code 2 (Shift).
pub const SHIFT_ARROW_UP: &[u8] = b"\x1b[1;2A";
pub const SHIFT_ARROW_DOWN: &[u8] = b"\x1b[1;2B";
pub const SHIFT_ARROW_RIGHT: &[u8] = b"\x1b[1;2C";
pub const SHIFT_ARROW_LEFT: &[u8] = b"\x1b[1;2D";
/// The modifier code rides as the tilde form's second parameter.
pub const SHIFT_PAGE_UP: &[u8] = b"\x1b[5;2~";
pub const SHIFT_PAGE_DOWN: &[u8] = b"\x1b[6;2~";
pub const SHIFT_FORWARD_DELETE: &[u8] = b"\x1b[3;2~";

/// Columns plain, Shift, Alt, Ctrl. F1-F4 are SS3 plain and xterm `CSI 1 ; m` modified; F5 up use
/// the tilde form with modifier code 2 Shift, 3 Alt, 5 Ctrl. xterm's numbering skips 16 and 22.
const F_KEYS: [[&[u8]; 4]; 12] = [
    [b"\x1bOP", b"\x1b[1;2P", b"\x1b[1;3P", b"\x1b[1;5P"],
    [b"\x1bOQ", b"\x1b[1;2Q", b"\x1b[1;3Q", b"\x1b[1;5Q"],
    [b"\x1bOR", b"\x1b[1;2R", b"\x1b[1;3R", b"\x1b[1;5R"],
    [b"\x1bOS", b"\x1b[1;2S", b"\x1b[1;3S", b"\x1b[1;5S"],
    [b"\x1b[15~", b"\x1b[15;2~", b"\x1b[15;3~", b"\x1b[15;5~"],
    [b"\x1b[17~", b"\x1b[17;2~", b"\x1b[17;3~", b"\x1b[17;5~"],
    [b"\x1b[18~", b"\x1b[18;2~", b"\x1b[18;3~", b"\x1b[18;5~"],
    [b"\x1b[19~", b"\x1b[19;2~", b"\x1b[19;3~", b"\x1b[19;5~"],
    [b"\x1b[20~", b"\x1b[20;2~", b"\x1b[20;3~", b"\x1b[20;5~"],
    [b"\x1b[21~", b"\x1b[21;2~", b"\x1b[21;3~", b"\x1b[21;5~"],
    [b"\x1b[23~", b"\x1b[23;2~", b"\x1b[23;3~", b"\x1b[23;5~"],
    [b"\x1b[24~", b"\x1b[24;2~", b"\x1b[24;3~", b"\x1b[24;5~"],
];
const PLAIN: usize = 0;
const SHIFT: usize = 1;
const ALT: usize = 2;
const CTRL: usize = 3;

const F_LABELS: [&str; 12] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
];

fn f_index(n: u8) -> Option<usize> {
    (1..=12).contains(&n).then(|| usize::from(n) - 1)
}

fn f_key_form(sequence: &[u8], column: usize) -> Option<&'static [u8]> {
    F_KEYS
        .iter()
        .find(|row| row[PLAIN] == sequence)
        .map(|row| row[column])
}

/// Keyed on bytes so bar and hardware keys share it; ESC, HOME and END have no row.
const SHIFTED_SEQUENCES: [(&[u8], &[u8]); 8] = [
    (TAB, BACK_TAB),
    (ARROW_UP, SHIFT_ARROW_UP),
    (ARROW_DOWN, SHIFT_ARROW_DOWN),
    (ARROW_RIGHT, SHIFT_ARROW_RIGHT),
    (ARROW_LEFT, SHIFT_ARROW_LEFT),
    (PAGE_UP, SHIFT_PAGE_UP),
    (PAGE_DOWN, SHIFT_PAGE_DOWN),
    (FORWARD_DELETE, SHIFT_FORWARD_DELETE),
];

/// Chosen rather than derived: the latch transform is blind to anything longer than one unit.
pub fn shifted_sequence(sequence: &[u8]) -> Option<&'static [u8]> {
    SHIFTED_SEQUENCES
        .iter()
        .find(|(plain, _)| *plain == sequence)
        .map(|(_, shifted)| *shifted)
        .or_else(|| f_key_form(sequence, SHIFT))
}

/// At most one flag per emission, tried Shift, Ctrl, then Alt; an unchosen flag stays armed.
pub fn modified_sequence(
    sequence: &[u8],
    latch: ModifierLatch,
) -> Option<(&'static [u8], Modifier)> {
    if latch.shift
        && let Some(variant) = shifted_sequence(sequence)
    {
        return Some((variant, Modifier::Shift));
    }
    if latch.ctrl.armed()
        && let Some(variant) = f_key_form(sequence, CTRL)
    {
        return Some((variant, Modifier::Ctrl));
    }
    if latch.alt.armed()
        && let Some(variant) = f_key_form(sequence, ALT)
    {
        return Some((variant, Modifier::Alt));
    }
    None
}

/// The xterm form for modifiers physically held on a hardware key, code `1 + Shift + 2·Alt +
/// 4·Ctrl` folded into the plain form; `None` with none held or no form (Esc, Enter, Backspace).
pub fn held_sequence(sequence: &[u8], held: Modifiers) -> Option<Vec<u8>> {
    let code = 1 + u8::from(held.shift) + 2 * u8::from(held.alt) + 4 * u8::from(held.ctrl);
    if code == 1 {
        return None;
    }
    if sequence == TAB {
        return Some(match (held.shift, held.alt) {
            (true, _) => BACK_TAB.to_vec(),
            (false, true) => [ESC, TAB].concat(),
            (false, false) => TAB.to_vec(),
        });
    }
    let (params, last): (&[u8], u8) = match sequence {
        [0x1b, b'[', last @ (b'A'..=b'D' | b'H' | b'F')] | [0x1b, b'O', last @ (b'P'..=b'S')] => {
            (b"1", *last)
        }
        [0x1b, b'[', params @ .., b'~']
            if !params.is_empty() && params.iter().all(u8::is_ascii_digit) =>
        {
            (params, b'~')
        }
        _ => return None,
    };
    let mut out = b"\x1b[".to_vec();
    out.extend_from_slice(params);
    out.extend_from_slice(&[b';', b'0' + code, last]);
    Some(out)
}

/// A pasted `"\r\n"` therefore sends two CRs.
pub fn text_bytes(text: &str) -> Vec<u8> {
    text.bytes()
        .map(|b| if b == b'\n' { ENTER_BYTE } else { b })
        .collect()
}

/// The pasted text's own cap, brackets excluded.
pub const PASTE_LIMIT: usize = 1 << 20;

pub const BRACKETED_PASTE_START: &[u8] = b"\x1b[200~";
pub const BRACKETED_PASTE_END: &[u8] = b"\x1b[201~";

/// Every paste's bytes. ESC and the 8-bit CSI are stripped with every other C0, DEL and C1
/// control, so pasted text can never close the bracket early; CRLF and LF become one CR.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len().min(PASTE_LIMIT) + 2 * BRACKETED_PASTE_END.len());
    if bracketed {
        out.extend_from_slice(BRACKETED_PASTE_START);
    }
    let start = out.len();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let kept = match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                '\r'
            }
            '\n' => '\r',
            '\t' => '\t',
            c if c.is_control() => continue,
            c => c,
        };
        let mut unit = [0u8; 4];
        let encoded = kept.encode_utf8(&mut unit).as_bytes();
        if out.len() - start + encoded.len() > PASTE_LIMIT {
            break;
        }
        out.extend_from_slice(encoded);
    }
    if out.len() == start {
        return Vec::new();
    }
    if bracketed {
        out.extend_from_slice(BRACKETED_PASTE_END);
    }
    out
}

/// `Ctrl`/`Alt`/`Shift` and `Fn` send nothing: they toggle the latch or the Tablet F-key row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarKey {
    Ctrl,
    Alt,
    Shift,
    Esc,
    Tab,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Del,
    Home,
    End,
    Fn,
    /// 1..=12; any other `n` sends nothing.
    F(u8),
}

impl BarKey {
    pub const ORDER: [BarKey; 12] = [
        BarKey::Ctrl,
        BarKey::Alt,
        BarKey::Shift,
        BarKey::Esc,
        BarKey::Tab,
        BarKey::Up,
        BarKey::Down,
        BarKey::Left,
        BarKey::Right,
        BarKey::PageUp,
        BarKey::PageDown,
        BarKey::Del,
    ];

    /// Its arrows are an inverted-T cluster laid out apart.
    pub const TABLET_ORDER: [BarKey; 11] = [
        BarKey::Ctrl,
        BarKey::Alt,
        BarKey::Shift,
        BarKey::Esc,
        BarKey::Tab,
        BarKey::Home,
        BarKey::End,
        BarKey::PageUp,
        BarKey::PageDown,
        BarKey::Del,
        BarKey::Fn,
    ];

    pub const FN_ROW: [BarKey; 12] = [
        BarKey::F(1),
        BarKey::F(2),
        BarKey::F(3),
        BarKey::F(4),
        BarKey::F(5),
        BarKey::F(6),
        BarKey::F(7),
        BarKey::F(8),
        BarKey::F(9),
        BarKey::F(10),
        BarKey::F(11),
        BarKey::F(12),
    ];

    pub fn label(self) -> &'static str {
        match self {
            BarKey::Ctrl => "Ctrl",
            BarKey::Alt => "Alt",
            BarKey::Shift => "Shift",
            BarKey::Esc => "Esc",
            BarKey::Tab => "Tab",
            BarKey::Up => "\u{2191}",
            BarKey::Down => "\u{2193}",
            BarKey::Left => "\u{2190}",
            BarKey::Right => "\u{2192}",
            BarKey::PageUp => "PgUp",
            BarKey::PageDown => "PgDn",
            BarKey::Del => "Del",
            BarKey::Home => "Home",
            BarKey::End => "End",
            BarKey::Fn => "Fn",
            BarKey::F(n) => f_index(n).map_or("", |i| F_LABELS[i]),
        }
    }

    /// A word, never the arrow glyph the cap draws.
    pub fn name(self) -> &'static str {
        match self {
            BarKey::Ctrl => "Control",
            BarKey::Alt => "Alt",
            BarKey::Shift => "Shift",
            BarKey::Esc => "Escape",
            BarKey::Tab => "Tab",
            BarKey::Up => "Up arrow",
            BarKey::Down => "Down arrow",
            BarKey::Left => "Left arrow",
            BarKey::Right => "Right arrow",
            BarKey::PageUp => "Page up",
            BarKey::PageDown => "Page down",
            BarKey::Del => "Delete",
            BarKey::Home => "Home",
            BarKey::End => "End",
            BarKey::Fn => "Function keys",
            BarKey::F(_) => self.label(),
        }
    }

    pub fn sequence(self) -> Option<&'static [u8]> {
        match self {
            BarKey::Ctrl | BarKey::Alt | BarKey::Shift | BarKey::Fn => None,
            BarKey::Home => Some(HOME),
            BarKey::End => Some(END),
            BarKey::F(n) => f_index(n).map(|i| F_KEYS[i][PLAIN]),
            BarKey::Esc => Some(ESC),
            BarKey::Tab => Some(TAB),
            BarKey::Up => Some(ARROW_UP),
            BarKey::Down => Some(ARROW_DOWN),
            BarKey::Left => Some(ARROW_LEFT),
            BarKey::Right => Some(ARROW_RIGHT),
            BarKey::PageUp => Some(PAGE_UP),
            BarKey::PageDown => Some(PAGE_DOWN),
            BarKey::Del => Some(FORWARD_DELETE),
        }
    }

    pub fn is_latch(self) -> bool {
        matches!(self, BarKey::Ctrl | BarKey::Alt | BarKey::Shift)
    }

    pub fn is_danger(self) -> bool {
        matches!(self, BarKey::Del)
    }

    pub fn separator_before(self) -> bool {
        matches!(self, BarKey::Tab | BarKey::PageUp | BarKey::Del)
    }

    pub fn tablet_separator_before(self) -> bool {
        matches!(self, BarKey::Tab | BarKey::Fn)
    }

    /// Once or Locked alike.
    pub fn armed(self, latch: ModifierLatch) -> bool {
        match self {
            BarKey::Ctrl => latch.ctrl.armed(),
            BarKey::Alt => latch.alt.armed(),
            BarKey::Shift => latch.shift,
            _ => false,
        }
    }
}

/// The rail's keys that no [`BarKey`] sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailKey {
    /// Typed literally, so an armed latch applies.
    Tilde,
    Pipe,
    /// [`BACK_TAB`] whatever the latch holds, consuming none of it.
    BackTab,
    /// Ctrl plus a character Ctrl can mask; any other character sends nothing.
    Chord(char),
}

impl RailKey {
    pub fn sequence(self) -> Option<&'static [u8]> {
        match self {
            RailKey::Tilde => Some(TILDE),
            RailKey::Pipe => Some(PIPE),
            RailKey::BackTab => Some(BACK_TAB),
            RailKey::Chord(_) => None,
        }
    }
}

/// What a key-bar or rail press did, for [`echo_label`]. Typing never yields one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Echo {
    Bar(BarKey),
    Rail(RailKey),
    /// The modifier's state after the press.
    Latch(Modifier, LatchState),
}

pub fn echo_label(echo: Echo) -> String {
    let sent = |name: &str| format!("sent {name}");
    match echo {
        Echo::Bar(BarKey::Esc) => sent("esc"),
        Echo::Bar(BarKey::Tab) => sent("tab"),
        Echo::Bar(key) => sent(key.label()),
        Echo::Rail(RailKey::Tilde) => sent("~"),
        Echo::Rail(RailKey::Pipe) => sent("|"),
        Echo::Rail(RailKey::BackTab) => sent("\u{21e7}\u{21e5}"),
        Echo::Rail(RailKey::Chord(ch)) => format!("sent ^{}", ch.to_ascii_uppercase()),
        Echo::Latch(modifier, state) => latch_label(modifier, state).to_string(),
    }
}

fn latch_label(modifier: Modifier, state: LatchState) -> &'static str {
    match (modifier, state) {
        (Modifier::Ctrl, LatchState::Off) => "ctrl off",
        (Modifier::Ctrl, LatchState::Once) => "ctrl \u{b7} pick a chord or type any key",
        (Modifier::Ctrl, LatchState::Locked) => "ctrl locked \u{b7} tap to release",
        (Modifier::Alt, LatchState::Off) => "alt off",
        (Modifier::Alt, LatchState::Once) => "alt one-shot",
        (Modifier::Alt, LatchState::Locked) => "alt locked \u{b7} tap to release",
        (Modifier::Shift, LatchState::Off) => "shift off",
        (Modifier::Shift, _) => "shift one-shot",
    }
}

/// `NamedKey` is non-exhaustive, so an unmapped key sends nothing. `Copy`/`Cut`/`Paste` send
/// nothing because the shell already routes them to `InputEvent::EditCommand`.
pub fn named_key_bytes(key: NamedKey) -> &'static [u8] {
    match key {
        NamedKey::Enter => &[ENTER_BYTE],
        NamedKey::Backspace => &[BACKSPACE_BYTE],
        NamedKey::Delete => FORWARD_DELETE,
        NamedKey::ArrowUp => ARROW_UP,
        NamedKey::ArrowDown => ARROW_DOWN,
        NamedKey::ArrowLeft => ARROW_LEFT,
        NamedKey::ArrowRight => ARROW_RIGHT,
        NamedKey::Home => HOME,
        NamedKey::End => END,
        NamedKey::Escape => ESC,
        NamedKey::Tab => TAB,
        NamedKey::Insert => INSERT,
        NamedKey::PageUp => PAGE_UP,
        NamedKey::PageDown => PAGE_DOWN,
        NamedKey::Copy | NamedKey::Cut | NamedKey::Paste => &[],
        NamedKey::F1 => F_KEYS[0][PLAIN],
        NamedKey::F2 => F_KEYS[1][PLAIN],
        NamedKey::F3 => F_KEYS[2][PLAIN],
        NamedKey::F4 => F_KEYS[3][PLAIN],
        NamedKey::F5 => F_KEYS[4][PLAIN],
        NamedKey::F6 => F_KEYS[5][PLAIN],
        NamedKey::F7 => F_KEYS[6][PLAIN],
        NamedKey::F8 => F_KEYS[7][PLAIN],
        NamedKey::F9 => F_KEYS[8][PLAIN],
        NamedKey::F10 => F_KEYS[9][PLAIN],
        NamedKey::F11 => F_KEYS[10][PLAIN],
        NamedKey::F12 => F_KEYS[11][PLAIN],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::super::harness::{held, hex, press};
    use super::super::source::KeystrokeSource;
    use super::*;

    #[test]
    fn a_paste_strips_esc_and_every_other_c0_control_but_tab_and_returns() {
        let text = "a\x1b[31mb\x00c\x07d\x08e\x7ff\tg\u{e9}";
        assert_eq!(paste_bytes(text, false), "a[31mbcdef\tg\u{e9}".as_bytes());
    }

    #[test]
    fn a_paste_strips_c1_controls_so_an_8_bit_csi_cannot_close_the_bracket() {
        let text = "a\u{9b}201~b\u{85}c";
        assert_eq!(paste_bytes(text, false), b"a201~bc");
        assert_eq!(paste_bytes(text, true), b"\x1b[200~a201~bc\x1b[201~");
    }

    #[test]
    fn an_embedded_bracket_close_cannot_end_the_paste_early() {
        let bytes = paste_bytes("x\x1b[201~rm -rf ~\n", true);
        assert_eq!(bytes, b"\x1b[200~x[201~rm -rf ~\r\x1b[201~");
        let closes = bytes
            .windows(BRACKETED_PASTE_END.len())
            .filter(|w| *w == BRACKETED_PASTE_END)
            .count();
        assert_eq!(closes, 1);
    }

    #[test]
    fn a_paste_normalises_crlf_and_lf_to_one_cr_each() {
        assert_eq!(paste_bytes("a\r\nb\nc\rd\n\n", false), b"a\rb\rc\rd\r\r");
    }

    #[test]
    fn a_paste_wraps_in_brackets_only_when_the_mode_is_on() {
        assert_eq!(paste_bytes("ls\nwc", true), b"\x1b[200~ls\rwc\x1b[201~");
        assert_eq!(paste_bytes("ls\nwc", false), b"ls\rwc");
    }

    #[test]
    fn a_paste_with_nothing_left_after_stripping_sends_nothing_even_bracketed() {
        assert!(paste_bytes("", true).is_empty());
        assert!(paste_bytes("\x1b\x00\x7f", true).is_empty());
    }

    #[test]
    fn a_paste_is_capped_at_one_mib_on_a_char_boundary() {
        let ascii = "a".repeat(PASTE_LIMIT + 10);
        assert_eq!(paste_bytes(&ascii, false).len(), PASTE_LIMIT);

        let wide = "\u{20ac}".repeat(PASTE_LIMIT / 3 + 10);
        let bytes = paste_bytes(&wide, true);
        let body = &bytes[BRACKETED_PASTE_START.len()..bytes.len() - BRACKETED_PASTE_END.len()];
        assert_eq!(body.len(), PASTE_LIMIT - PASTE_LIMIT % 3);
        assert!(std::str::from_utf8(body).is_ok());
        assert!(bytes.ends_with(BRACKETED_PASTE_END));
    }

    #[test]
    fn every_bar_key_sends_the_documented_sequence() {
        let expected: [(BarKey, &str); 9] = [
            (BarKey::Esc, "1b"),
            (BarKey::Tab, "09"),
            (BarKey::Up, "1b5b41"),
            (BarKey::Down, "1b5b42"),
            (BarKey::Left, "1b5b44"),
            (BarKey::Right, "1b5b43"),
            (BarKey::PageUp, "1b5b357e"),
            (BarKey::PageDown, "1b5b367e"),
            (BarKey::Del, "1b5b337e"),
        ];
        for (key, hex_bytes) in expected {
            let mut source = KeystrokeSource::new();
            assert_eq!(hex(&source.on_bar_key(key).bytes), hex_bytes, "{key:?}");
        }
        assert!(BarKey::Ctrl.sequence().is_none());
        assert!(BarKey::Alt.sequence().is_none());
        assert!(BarKey::Shift.sequence().is_none());
    }

    #[test]
    fn every_shifted_bar_key_sends_the_documented_variant() {
        let expected: [(BarKey, &str); 8] = [
            (BarKey::Tab, "1b5b5a"),
            (BarKey::Up, "1b5b313b3241"),
            (BarKey::Down, "1b5b313b3242"),
            (BarKey::Left, "1b5b313b3244"),
            (BarKey::Right, "1b5b313b3243"),
            (BarKey::PageUp, "1b5b353b327e"),
            (BarKey::PageDown, "1b5b363b327e"),
            (BarKey::Del, "1b5b333b327e"),
        ];
        for (key, hex_bytes) in expected {
            let mut source = KeystrokeSource::new();
            source.on_bar_key(BarKey::Shift);
            assert_eq!(hex(&source.on_bar_key(key).bytes), hex_bytes, "{key:?}");
        }

        let mut source = KeystrokeSource::new();
        source.on_bar_key(BarKey::Shift);
        assert_eq!(hex(&source.on_bar_key(BarKey::Esc).bytes), "1b");
        assert!(shifted_sequence(ESC).is_none());
        assert!(shifted_sequence(HOME).is_none(), "nor Home/End");
        assert!(shifted_sequence(END).is_none());
    }

    #[test]
    fn hardware_f_keys_send_the_bars_plain_forms() {
        let keys = [
            NamedKey::F1,
            NamedKey::F2,
            NamedKey::F3,
            NamedKey::F4,
            NamedKey::F5,
            NamedKey::F6,
            NamedKey::F7,
            NamedKey::F8,
            NamedKey::F9,
            NamedKey::F10,
            NamedKey::F11,
            NamedKey::F12,
        ];
        for (row, key) in F_KEYS.iter().zip(keys) {
            assert_eq!(named_key_bytes(key), row[PLAIN], "{key:?}");
        }
        assert!(named_key_bytes(NamedKey::F13).is_empty());
        assert!(named_key_bytes(NamedKey::F24).is_empty());
    }

    /// `(key, plain, Shift, Alt, Ctrl)`.
    type FRow = (u8, Seq, Seq, Seq, Seq);
    type Seq = &'static [u8];

    /// Spelled out rather than read back from [`F_KEYS`].
    const F_EXPECTED: [FRow; 12] = [
        (1, b"\x1bOP", b"\x1b[1;2P", b"\x1b[1;3P", b"\x1b[1;5P"),
        (2, b"\x1bOQ", b"\x1b[1;2Q", b"\x1b[1;3Q", b"\x1b[1;5Q"),
        (3, b"\x1bOR", b"\x1b[1;2R", b"\x1b[1;3R", b"\x1b[1;5R"),
        (4, b"\x1bOS", b"\x1b[1;2S", b"\x1b[1;3S", b"\x1b[1;5S"),
        (5, b"\x1b[15~", b"\x1b[15;2~", b"\x1b[15;3~", b"\x1b[15;5~"),
        (6, b"\x1b[17~", b"\x1b[17;2~", b"\x1b[17;3~", b"\x1b[17;5~"),
        (7, b"\x1b[18~", b"\x1b[18;2~", b"\x1b[18;3~", b"\x1b[18;5~"),
        (8, b"\x1b[19~", b"\x1b[19;2~", b"\x1b[19;3~", b"\x1b[19;5~"),
        (9, b"\x1b[20~", b"\x1b[20;2~", b"\x1b[20;3~", b"\x1b[20;5~"),
        (10, b"\x1b[21~", b"\x1b[21;2~", b"\x1b[21;3~", b"\x1b[21;5~"),
        (11, b"\x1b[23~", b"\x1b[23;2~", b"\x1b[23;3~", b"\x1b[23;5~"),
        (12, b"\x1b[24~", b"\x1b[24;2~", b"\x1b[24;3~", b"\x1b[24;5~"),
    ];

    fn tap_with(latches: &[BarKey], key: BarKey) -> (Vec<u8>, ModifierLatch) {
        let mut source = KeystrokeSource::new();
        for latch in latches {
            source.on_bar_key(*latch);
        }
        let bytes = source.on_bar_key(key).bytes;
        (bytes, source.latch())
    }

    #[test]
    fn every_f_key_sends_its_xterm_form_plain_and_under_each_modifier() {
        for (n, plain, shift, alt, ctrl) in F_EXPECTED {
            let key = BarKey::F(n);
            assert_eq!(key.sequence(), Some(plain), "{key:?}");
            assert_eq!(tap_with(&[], key).0, plain, "{key:?}");
            for (latch, form) in [
                (BarKey::Shift, shift),
                (BarKey::Alt, alt),
                (BarKey::Ctrl, ctrl),
            ] {
                let (bytes, left) = tap_with(&[latch], key);
                assert_eq!(bytes, form, "{latch:?}+{key:?}");
                assert!(!left.armed(), "{latch:?}+{key:?} spends its one shot");
            }
            assert_eq!(key.label(), format!("F{n}"));
            assert_eq!(key.name(), key.label());
        }
    }

    #[test]
    fn home_and_end_send_the_hardware_keys_bytes_and_have_no_shifted_form() {
        assert_eq!(tap_with(&[], BarKey::Home).0, b"\x1b[H");
        assert_eq!(tap_with(&[], BarKey::End).0, b"\x1b[F");
        assert_eq!(
            BarKey::Home.sequence(),
            Some(named_key_bytes(NamedKey::Home))
        );
        assert_eq!(BarKey::End.sequence(), Some(named_key_bytes(NamedKey::End)));
        let (bytes, left) = tap_with(&[BarKey::Shift], BarKey::Home);
        assert_eq!(bytes, b"\x1b[H");
        assert!(left.shift);
    }

    #[test]
    fn one_parameter_per_f_key_shift_first_and_the_rest_stays_armed() {
        let (bytes, left) = tap_with(&[BarKey::Ctrl, BarKey::Shift], BarKey::F(5));
        assert_eq!(bytes, b"\x1b[15;2~", "Shift's form, no Ctrl folded in");
        assert!(left.ctrl.armed() && !left.shift);
        let (bytes, left) = tap_with(&[BarKey::Alt, BarKey::Ctrl], BarKey::F(5));
        assert_eq!(bytes, b"\x1b[15;5~", "Ctrl before Alt");
        assert!(left.alt.armed() && !left.ctrl.armed());
        // Ctrl/Alt forms exist on the F-keys alone: an arrow keeps both armed.
        let (bytes, left) = tap_with(&[BarKey::Ctrl, BarKey::Alt], BarKey::Up);
        assert_eq!(bytes, ARROW_UP);
        assert!(left.ctrl.armed() && left.alt.armed());
    }

    #[test]
    fn every_echo_reads_its_exact_label() {
        let latch = |m, s| Echo::Latch(m, s);
        let cases: [(Echo, &str); 26] = [
            (Echo::Rail(RailKey::Chord('c')), "sent ^C"),
            (Echo::Bar(BarKey::Esc), "sent esc"),
            (Echo::Bar(BarKey::Tab), "sent tab"),
            (Echo::Rail(RailKey::BackTab), "sent \u{21e7}\u{21e5}"),
            (Echo::Rail(RailKey::Tilde), "sent ~"),
            (Echo::Rail(RailKey::Pipe), "sent |"),
            (Echo::Bar(BarKey::Up), "sent \u{2191}"),
            (Echo::Bar(BarKey::Down), "sent \u{2193}"),
            (Echo::Bar(BarKey::Left), "sent \u{2190}"),
            (Echo::Bar(BarKey::Right), "sent \u{2192}"),
            (Echo::Bar(BarKey::PageUp), "sent PgUp"),
            (Echo::Bar(BarKey::PageDown), "sent PgDn"),
            (Echo::Bar(BarKey::Home), "sent Home"),
            (Echo::Bar(BarKey::End), "sent End"),
            (Echo::Bar(BarKey::Del), "sent Del"),
            (Echo::Bar(BarKey::F(5)), "sent F5"),
            (
                latch(Modifier::Ctrl, LatchState::Once),
                "ctrl \u{b7} pick a chord or type any key",
            ),
            (
                latch(Modifier::Ctrl, LatchState::Locked),
                "ctrl locked \u{b7} tap to release",
            ),
            (latch(Modifier::Ctrl, LatchState::Off), "ctrl off"),
            (latch(Modifier::Alt, LatchState::Once), "alt one-shot"),
            (
                latch(Modifier::Alt, LatchState::Locked),
                "alt locked \u{b7} tap to release",
            ),
            (latch(Modifier::Alt, LatchState::Off), "alt off"),
            (latch(Modifier::Shift, LatchState::Once), "shift one-shot"),
            (latch(Modifier::Shift, LatchState::Off), "shift off"),
            (Echo::Rail(RailKey::Chord('w')), "sent ^W"),
            (Echo::Rail(RailKey::Chord('[')), "sent ^["),
        ];
        for (echo, label) in cases {
            assert_eq!(echo_label(echo), label, "{echo:?}");
        }
    }

    #[test]
    fn the_rail_literals_send_their_own_bytes() {
        assert_eq!(hex(RailKey::Tilde.sequence().unwrap_or_default()), "7e");
        assert_eq!(hex(RailKey::Pipe.sequence().unwrap_or_default()), "7c");
        assert_eq!(RailKey::BackTab.sequence(), Some(BACK_TAB));
        assert_eq!(RailKey::Chord('c').sequence(), None);
    }

    #[test]
    fn fn_and_an_out_of_range_f_key_send_nothing_and_arm_nothing() {
        for key in [BarKey::Fn, BarKey::F(0), BarKey::F(13)] {
            let mut source = KeystrokeSource::new();
            let emission = source.on_bar_key(key);
            assert!(emission.bytes.is_empty(), "{key:?}");
            assert_eq!(emission.class, super::super::source::InputClass::None);
            assert!(!source.latch().armed());
            assert!(!key.is_latch());
        }
        assert_eq!(BarKey::F(13).label(), "");
    }

    #[test]
    fn the_tablet_row_and_the_fn_row_keep_their_own_order() {
        assert_eq!(
            BarKey::TABLET_ORDER.map(BarKey::label),
            [
                "Ctrl", "Alt", "Shift", "Esc", "Tab", "Home", "End", "PgUp", "PgDn", "Del", "Fn"
            ]
        );
        let rules: Vec<&str> = BarKey::TABLET_ORDER
            .iter()
            .filter(|key| key.tablet_separator_before())
            .map(|key| key.label())
            .collect();
        assert_eq!(rules, ["Tab", "Fn"]);
        assert_eq!(BarKey::FN_ROW.map(BarKey::label), F_LABELS);
        assert_eq!(BarKey::ORDER.len(), 12, "the Compact row is untouched");
    }

    #[test]
    fn the_bar_order_and_grouping_match_the_incumbent() {
        assert_eq!(
            BarKey::ORDER.map(BarKey::label),
            [
                "Ctrl", "Alt", "Shift", "Esc", "Tab", "\u{2191}", "\u{2193}", "\u{2190}",
                "\u{2192}", "PgUp", "PgDn", "Del"
            ]
        );
        let separators: Vec<&str> = BarKey::ORDER
            .iter()
            .filter(|key| key.separator_before())
            .map(|key| key.label())
            .collect();
        assert_eq!(separators, ["Tab", "PgUp", "Del"], "three group rules");
        let latches: Vec<&str> = BarKey::ORDER
            .iter()
            .filter(|key| key.is_latch())
            .map(|key| key.label())
            .collect();
        assert_eq!(latches, ["Ctrl", "Alt", "Shift"], "three latch keys, first");
        assert!(BarKey::Del.is_danger());
        assert!(!BarKey::Esc.is_danger());
    }

    #[test]
    fn a_named_key_and_its_bar_twin_send_the_same_bytes() {
        assert_eq!(named_key_bytes(NamedKey::ArrowUp), ARROW_UP);
        assert_eq!(named_key_bytes(NamedKey::Escape), ESC);
        assert_eq!(named_key_bytes(NamedKey::Tab), TAB);
        assert_eq!(named_key_bytes(NamedKey::Delete), FORWARD_DELETE);
        assert_eq!(named_key_bytes(NamedKey::Enter), &[ENTER_BYTE]);
        assert_eq!(named_key_bytes(NamedKey::Backspace), &[BACKSPACE_BYTE]);

        assert_eq!(
            shifted_sequence(named_key_bytes(NamedKey::Tab)),
            Some(BACK_TAB)
        );
        assert_eq!(
            shifted_sequence(named_key_bytes(NamedKey::ArrowUp)),
            shifted_sequence(BarKey::Up.sequence().expect("an arrow has a sequence"))
        );
        assert!(
            shifted_sequence(named_key_bytes(NamedKey::Enter)).is_none(),
            "Return has no shifted form here"
        );
    }

    #[test]
    fn insert_sends_the_conventional_csi_sequence() {
        assert_eq!(named_key_bytes(NamedKey::Insert), INSERT);
        assert_eq!(hex(INSERT), "1b5b327e");
    }

    #[test]
    fn hardware_page_up_and_page_down_send_the_bars_paging_bytes() {
        assert_eq!(hex(named_key_bytes(NamedKey::PageUp)), "1b5b357e");
        assert_eq!(hex(named_key_bytes(NamedKey::PageDown)), "1b5b367e");
    }

    #[test]
    fn every_named_key_sends_its_plain_bytes_with_no_modifier_held() {
        let cases: [(NamedKey, &str); 24] = [
            (NamedKey::ArrowUp, "1b5b41"),
            (NamedKey::ArrowDown, "1b5b42"),
            (NamedKey::ArrowRight, "1b5b43"),
            (NamedKey::ArrowLeft, "1b5b44"),
            (NamedKey::Home, "1b5b48"),
            (NamedKey::End, "1b5b46"),
            (NamedKey::Insert, "1b5b327e"),
            (NamedKey::Delete, "1b5b337e"),
            (NamedKey::PageUp, "1b5b357e"),
            (NamedKey::PageDown, "1b5b367e"),
            (NamedKey::Tab, "09"),
            (NamedKey::Escape, "1b"),
            (NamedKey::F1, "1b4f50"),
            (NamedKey::F2, "1b4f51"),
            (NamedKey::F3, "1b4f52"),
            (NamedKey::F4, "1b4f53"),
            (NamedKey::F5, "1b5b31357e"),
            (NamedKey::F6, "1b5b31377e"),
            (NamedKey::F7, "1b5b31387e"),
            (NamedKey::F8, "1b5b31397e"),
            (NamedKey::F9, "1b5b32307e"),
            (NamedKey::F10, "1b5b32317e"),
            (NamedKey::F11, "1b5b32337e"),
            (NamedKey::F12, "1b5b32347e"),
        ];
        let mut source = KeystrokeSource::new();
        for (key, expected) in cases {
            assert_eq!(press(&mut source, key, Modifiers::default()), expected);
        }
    }

    #[test]
    fn a_held_modifier_folds_its_xterm_code_into_the_keys_plain_form() {
        let (shift, alt, ctrl) = (
            held(true, false, false),
            held(false, true, false),
            held(false, false, true),
        );
        let cases: [(NamedKey, Modifiers, &str); 18] = [
            (NamedKey::ArrowLeft, ctrl, "1b5b313b3544"),
            (NamedKey::ArrowRight, alt, "1b5b313b3343"),
            (NamedKey::ArrowUp, shift, "1b5b313b3241"),
            (NamedKey::ArrowUp, held(true, false, true), "1b5b313b3641"),
            (NamedKey::ArrowDown, held(false, true, true), "1b5b313b3742"),
            (NamedKey::Home, ctrl, "1b5b313b3548"),
            (NamedKey::End, shift, "1b5b313b3246"),
            (NamedKey::PageUp, ctrl, "1b5b353b357e"),
            (NamedKey::PageDown, held(true, true, true), "1b5b363b387e"),
            (NamedKey::Insert, shift, "1b5b323b327e"),
            (NamedKey::Delete, ctrl, "1b5b333b357e"),
            (NamedKey::F1, held(true, false, true), "1b5b313b3650"),
            (NamedKey::F4, alt, "1b5b313b3353"),
            (NamedKey::F5, alt, "1b5b31353b337e"),
            (NamedKey::F12, held(true, true, false), "1b5b32343b347e"),
            (NamedKey::Tab, shift, "1b5b5a"),
            (NamedKey::Tab, ctrl, "09"),
            (NamedKey::Tab, alt, "1b09"),
        ];
        let mut source = KeystrokeSource::new();
        for (key, mods, expected) in cases {
            assert_eq!(press(&mut source, key, mods), expected, "{key:?} {mods:?}");
        }
    }

    #[test]
    fn escape_enter_and_backspace_have_no_held_form() {
        let all = held(true, true, true);
        for sequence in [ESC, &[ENTER_BYTE][..], &[BACKSPACE_BYTE][..], b""] {
            assert_eq!(held_sequence(sequence, all), None, "{sequence:?}");
        }
        let meta = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        assert_eq!(held_sequence(ARROW_LEFT, meta), None, "Meta has no code");
        assert_eq!(held_sequence(ARROW_LEFT, Modifiers::default()), None);
    }

    #[test]
    fn the_clipboard_named_keys_send_nothing_here_deliberately() {
        // Handled on the `EditCommand` path instead.
        for key in [NamedKey::Copy, NamedKey::Cut, NamedKey::Paste] {
            assert!(
                named_key_bytes(key).is_empty(),
                "{key:?} is handled via EditCommand, not re-sent as bytes"
            );
        }
    }
}
