use anyhow::{Result, bail, ensure};

// Ordinary US keys have the same physical positions in PC scan set 1 and
// Linux evdev. Navigation keys and Meta need platform-specific encodings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Key {
    Scan(u8),
    Meta,
    Home,
    Up,
    PageUp,
    Left,
    Right,
    End,
    Down,
    PageDown,
    Insert,
    Delete,
}
use Key::*;
const CTRL: Key = Scan(29);
const SHIFT: Key = Scan(42);
const ALT: Key = Scan(56);

const US_ROWS: &[(u8, &str, &str)] = &[
    (2, "1234567890-=", "!@#$%^&*()_+"),
    (16, "qwertyuiop[]", "QWERTYUIOP{}"),
    (30, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
    (43, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
];

fn character(c: char) -> Result<(Key, bool)> {
    match c {
        '\t' => return Ok((Scan(15), false)),
        '\n' => return Ok((Scan(28), false)),
        ' ' => return Ok((Scan(57), false)),
        _ => {}
    }
    for &(start, plain, shifted) in US_ROWS {
        if let Some(i) = plain.find(c) {
            return Ok((Scan(start + i as u8), false));
        }
        if let Some(i) = shifted.find(c) {
            return Ok((Scan(start + i as u8), true));
        }
    }
    bail!("unsupported US keyboard character: {c:?}")
}

fn key(name: &str) -> Result<(Key, bool)> {
    let code = match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => CTRL,
        "shift" => SHIFT,
        "alt" => ALT,
        "meta" | "super" | "win" => Meta,
        "esc" | "escape" => Scan(1),
        "backspace" => Scan(14),
        "tab" => Scan(15),
        "enter" | "return" => Scan(28),
        "space" => Scan(57),
        "capslock" => Scan(58),
        "home" => Home,
        "up" => Up,
        "pageup" | "pgup" => PageUp,
        "left" => Left,
        "right" => Right,
        "end" => End,
        "down" => Down,
        "pagedown" | "pgdn" => PageDown,
        "insert" | "ins" => Insert,
        "delete" | "del" => Delete,
        "f10" => Scan(68),
        "f11" => Scan(87),
        "f12" => Scan(88),
        "plus" => return character('+'),
        s => match s.as_bytes() {
            [b'f', n @ b'1'..=b'9'] => Scan(59 + *n - b'1'),
            [c] => return character(char::from(*c)),
            _ => bail!("unknown key: {name:?}"),
        },
    };
    Ok((code, false))
}

pub(crate) fn chord(input: &str) -> Result<Vec<Key>> {
    let mut keys = Vec::new();
    let mut needs_shift = false;
    for name in input.split('+').map(str::trim) {
        ensure!(!name.is_empty(), "empty key in chord: {input:?}");
        let (code, shifted) = key(name)?;
        ensure!(!keys.contains(&code), "duplicate key: {name:?}");
        keys.push(code);
        needs_shift |= shifted;
    }
    if needs_shift && !keys.contains(&SHIFT) {
        keys.push(SHIFT);
    }
    keys.sort_by_key(|&code| !matches!(code, CTRL | SHIFT | ALT | Meta));
    Ok(keys)
}

pub(crate) fn text(input: &str) -> Result<Vec<Vec<Key>>> {
    input
        .chars()
        .map(|c| {
            let (code, shifted) = character(c)?;
            Ok(if shifted {
                vec![SHIFT, code]
            } else {
                vec![code]
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_put_modifiers_first_and_resolve_aliases() {
        assert_eq!(
            chord("A + control + Shift").unwrap(),
            [Scan(29), Scan(42), Scan(30)]
        );
        assert_eq!(chord("Enter").unwrap(), [Scan(28)]);
        assert_eq!(chord("Alt+F4").unwrap(), [Scan(56), Scan(62)]);
        assert_eq!(
            chord("ctrl+shift+plus").unwrap(),
            [Scan(29), Scan(42), Scan(13)]
        );
    }

    #[test]
    fn invalid_chords_fail_as_a_whole() {
        for input in ["", "+a", "a+", "a++b", "a+bad", "ctrl+control", "A+a"] {
            assert!(chord(input).is_err(), "{input:?}");
        }
    }

    #[test]
    fn text_plans_each_character_separately() {
        assert_eq!(
            text("aA !").unwrap(),
            [
                vec![Scan(30)],
                vec![Scan(42), Scan(30)],
                vec![Scan(57)],
                vec![Scan(42), Scan(2)]
            ]
        );
        assert_eq!(text("\n\t").unwrap(), [vec![Scan(28)], vec![Scan(15)]]);
    }

    #[test]
    fn text_validates_the_entire_input() {
        let printable: String = (' '..='~').collect();
        assert_eq!(text(&printable).unwrap().len(), 95);
        assert!(text("valid prefixé").is_err());
        assert!(text("valid prefix\0").is_err());
    }
}
