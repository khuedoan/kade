use super::FieldOwner;
use crate::query::{Edit, HistoryStep, Motion, Privacy, Selection};
use gpui::{Context, Keystroke, Modifiers};

pub(crate) fn key<V: FieldOwner>(
    view: &mut V,
    field: V::Field,
    k: &Keystroke,
    cx: &mut Context<V>,
) {
    let Some(active) = view.field_ref(field) else {
        return;
    };
    let modifiers = k.modifiers;
    let mac = cx.platform_info().is_mac();
    let chord = Modifiers {
        shift: false,
        ..modifiers
    };
    let control = mac && chord == Modifiers::control();
    let primary = chord == Modifiers::secondary_key(cx);
    let clipboard = (modifiers.control || modifiers.platform) && !modifiers.alt;
    let (left, right) = if mac && modifiers.platform {
        (Motion::Start, Motion::End)
    } else if mac && modifiers.alt {
        (Motion::PreviousWord, Motion::WordEnd)
    } else if !mac && modifiers.control {
        (Motion::PreviousWord, Motion::NextWord)
    } else {
        (Motion::Left, Motion::Right)
    };
    let selection = Selection::from_shift(modifiers.shift);
    let edit = match k.key.as_str() {
        "a" if control => Edit::Move(Motion::Start, selection),
        "e" if control => Edit::Move(Motion::End, selection),
        "b" if control => Edit::Move(Motion::Left, selection),
        "f" if control => Edit::Move(Motion::Right, selection),
        "h" if control => Edit::Delete(Motion::Left),
        "d" if control => Edit::Delete(Motion::Right),
        "k" if control => Edit::Delete(Motion::End),
        "a" if primary => Edit::SelectAll,
        "z" if primary && modifiers.shift => Edit::History(HistoryStep::Redo),
        "z" if primary => Edit::History(HistoryStep::Undo),
        "y" if !mac && modifiers == Modifiers::control() => Edit::History(HistoryStep::Redo),
        "c" | "x" if clipboard => {
            cx.stop_propagation();
            let selected = active.query.selected_text();
            if active.privacy == Privacy::Private || selected.is_empty() {
                return;
            }
            view.copy(selected.to_owned(), cx);
            if k.key == "c" {
                return;
            }
            Edit::Cut
        }
        "v" if clipboard => {
            cx.stop_propagation();
            let Some(text) = view.paste(cx) else { return };
            Edit::Paste(text)
        }
        "left" => Edit::Move(left, selection),
        "right" => Edit::Move(right, selection),
        "home" => Edit::Move(Motion::Start, selection),
        "end" => Edit::Move(Motion::End, selection),
        "backspace" => Edit::Delete(left),
        "delete" => Edit::Delete(right),
        _ => {
            if !modifiers.platform && (!modifiers.control || modifiers.alt) {
                cx.propagate();
            }
            return;
        }
    };

    view.edit(field, edit, cx);
    cx.stop_propagation();
}
