use super::{VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_RETURN};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Virtual(u16),
    Character(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stroke {
    pub key: Key,
    pub modifiers: u8,
    pub repeat: u16,
}

pub fn modifier_keys(flags: u8) -> Vec<u16> {
    [(1, VK_LSHIFT), (2, VK_LCONTROL), (4, VK_LMENU)]
        .into_iter()
        .filter_map(|(bit, key)| (flags & bit != 0).then_some(key))
        .collect()
}

// Port the .NET Pane SendKeys subset. The existing Rust chord parser handles
// individual virtual keys, and the SendKeys syntax also needs group state.
pub fn parse(sequence: &str) -> Option<Vec<Stroke>> {
    let mut input = sequence.chars().peekable();
    let mut groups = vec![0];
    let mut output = Vec::new();
    while input.peek().is_some() {
        if input.next_if_eq(&')').is_some() {
            if groups.len() == 1 {
                return None;
            }
            groups.pop();
            continue;
        }
        let mut modifiers = *groups.last()?;
        while let Some(ch) = input.next_if(|ch| matches!(ch, '+' | '^' | '%')) {
            modifiers |= match ch {
                '+' => 1,
                '^' => 2,
                '%' => 4,
                _ => unreachable!(),
            };
        }
        let (key, repeat) = match input.next()? {
            '(' => {
                groups.push(modifiers);
                continue;
            }
            '{' => {
                let mut token = String::new();
                loop {
                    match input.next()? {
                        '}' => break,
                        ch => token.push(ch),
                    }
                }
                if token.is_empty() && input.next_if_eq(&'}').is_some() {
                    token.push('}');
                }
                let mut words = token.split(' ').filter(|word| !word.is_empty());
                let key = named_key(words.next()?)?;
                let repeat = match words.next() {
                    Some(count) => count.parse::<u16>().ok()?,
                    None => 1,
                };
                // Match the old Pane parser's per-token repeat bound. It
                // rejects invalid expressions before they can flood input.
                if !(1..=10_000).contains(&repeat) || words.next().is_some() {
                    return None;
                }
                (key, repeat)
            }
            '~' => (Key::Virtual(VK_RETURN), 1),
            ')' | '}' | '[' | ']' => return None,
            ch => (Key::Character(ch), 1),
        };
        output.push(Stroke {
            key,
            modifiers,
            repeat,
        });
    }
    (groups.len() == 1).then_some(output)
}

fn named_key(name: &str) -> Option<Key> {
    let upper = name.to_ascii_uppercase();
    let key = match upper.as_str() {
        "BKSP" => super::VK_BACK,
        "INS" | "INSERT" => 45,
        "CAPSLOCK" => 20,
        "NUMLOCK" => 144,
        "SCROLLLOCK" => 145,
        "PRTSC" => 44,
        "BREAK" => 3,
        "HELP" => 47,
        "ADD" => 107,
        "SUBTRACT" => 109,
        "MULTIPLY" => 106,
        "DIVIDE" => 111,
        "ENTER" | "RETURN" | "TAB" | "ESC" | "ESCAPE" | "BACKSPACE" | "BS" | "DELETE" | "DEL"
        | "HOME" | "END" | "PGUP" | "PGDN" | "LEFT" | "RIGHT" | "UP" | "DOWN" => {
            *super::parse_vk_chord(name)?.first()?
        }
        _ => {
            let mut chars = name.chars();
            let first = chars.next()?;
            if chars.next().is_none() {
                return Some(Key::Character(first));
            }
            if let Some(n) = upper.strip_prefix('F').and_then(|n| n.parse::<u16>().ok())
                && (1..=24).contains(&n)
            {
                return Some(Key::Virtual(111 + n));
            }
            return None;
        }
    };
    Some(Key::Virtual(key))
}
