use egui::{Event, Key, Ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Navigation {
    Select(usize),
    Enter,
    Open,
    Parent,
    Toggle,
    Clear,
}

impl Navigation {
    pub fn read(ui: &Ui, current: Option<usize>, count: usize) -> Option<Self> {
        use Key::*;
        ui.input_mut(|input| {
            let (key, modifiers, command) = input.events.iter().find_map(|event| {
                let Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    ..
                } = *event
                else {
                    return None;
                };
                let command = if modifiers.command && !modifiers.alt && !modifiers.shift {
                    match key {
                        ArrowUp => Self::Parent,
                        ArrowDown => Self::Enter,
                        _ => return None,
                    }
                } else if !modifiers.any() || modifiers.shift_only() {
                    match key {
                        Escape => Self::Clear,
                        ArrowLeft | Backspace | H => Self::Parent,
                        ArrowRight | L => Self::Enter,
                        Enter => Self::Open,
                        Space => Self::Toggle,
                        _ => Self::Select(step(key, current, count)?),
                    }
                } else {
                    return None;
                };
                Some((key, modifiers, command))
            })?;
            input.consume_key(modifiers, key);
            Some(command)
        })
    }
}

fn step(key: Key, current: Option<usize>, count: usize) -> Option<usize> {
    use Key::*;
    let last = count.checked_sub(1)?;
    match key {
        ArrowDown | J => Some(current.filter(|&i| i < last).map_or(0, |i| i + 1)),
        ArrowUp | K => Some(current.filter(|&i| i > 0).map_or(last, |i| i - 1)),
        PageDown => Some(current.map_or(0, |i| (i + 15).min(last))),
        PageUp => Some(current.unwrap_or(0).saturating_sub(15)),
        Home => Some(0),
        End => Some(last),
        _ => None,
    }
}
