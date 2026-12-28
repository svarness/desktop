use anyhow::{Result, bail, ensure};

const CTRL: i32 = 29;
const SHIFT: i32 = 42;
const ALT: i32 = 56;
const META: i32 = 125;

// Each run starts at a Linux evdev keycode, not an XKB keycode.
const US_ROWS: &[(i32, &str, &str)] = &[
    (2, "1234567890-=", "!@#$%^&*()_+"),
    (16, "qwertyuiop[]", "QWERTYUIOP{}"),
    (30, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
    (43, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
];

fn character(c: char) -> Result<(i32, bool)> {
    match c {
        '\t' => return Ok((15, false)),
        '\n' => return Ok((28, false)),
        ' ' => return Ok((57, false)),
        _ => {}
    }
    for &(start, plain, shifted) in US_ROWS {
        if let Some(i) = plain.find(c) {
            return Ok((start + i as i32, false));
        }
        if let Some(i) = shifted.find(c) {
            return Ok((start + i as i32, true));
        }
    }
    bail!("unsupported US keyboard character: {c:?}")
}

fn key(name: &str) -> Result<(i32, bool)> {
    let code = match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => CTRL,
        "shift" => SHIFT,
        "alt" => ALT,
        "meta" | "super" | "win" => META,
        "esc" | "escape" => 1,
        "backspace" => 14,
        "tab" => 15,
        "enter" | "return" => 28,
        "space" => 57,
        "capslock" => 58,
        "home" => 102,
        "up" => 103,
        "pageup" | "pgup" => 104,
        "left" => 105,
        "right" => 106,
        "end" => 107,
        "down" => 108,
        "pagedown" | "pgdn" => 109,
        "insert" | "ins" => 110,
        "delete" | "del" => 111,
        "f10" => 68,
        "f11" => 87,
        "f12" => 88,
        "plus" => return character('+'),
        s => match s.as_bytes() {
            [b'f', n @ b'1'..=b'9'] => 59 + i32::from(*n - b'1'),
            [c] => return character(char::from(*c)),
            _ => bail!("unknown key: {name:?}"),
        },
    };
    Ok((code, false))
}

pub(crate) fn chord(input: &str) -> Result<Vec<i32>> {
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
    keys.sort_by_key(|&code| !matches!(code, CTRL | SHIFT | ALT | META));
    Ok(keys)
}

pub(crate) fn text(input: &str) -> Result<Vec<Vec<i32>>> {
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
        assert_eq!(chord("A + control + Shift").unwrap(), [29, 42, 30]);
        assert_eq!(chord("Enter").unwrap(), [28]);
        assert_eq!(chord("Alt+F4").unwrap(), [56, 62]);
        assert_eq!(chord("ctrl+shift+plus").unwrap(), [29, 42, 13]);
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
            [vec![30], vec![42, 30], vec![57], vec![42, 2]]
        );
        assert_eq!(text("\n\t").unwrap(), [vec![28], vec![15]]);
    }

    #[test]
    fn text_validates_the_entire_input() {
        let printable: String = (' '..='~').collect();
        assert_eq!(text(&printable).unwrap().len(), 95);
        assert!(text("valid prefixé").is_err());
        assert!(text("valid prefix\0").is_err());
    }
}
