// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The list of people under a recipient line: egui's `CompletionPopup` (egui 0.37,
//! MIT OR Apache-2.0), with a way to take a person off the suggestions, as Outlook's
//! Auto-Complete List has. The row chosen shows a × at its right; a click on it, or Shift+Delete or
//! Shift+Backspace (a Mac's keyboard has no Delete key), takes that person off and leaves the
//! keyboard in the line. egui's own list keeps which row is chosen to itself and has a button per
//! row and nothing else, so the list is drawn here: the keys, the choosing and the taking are
//! egui's.

use egui::text::{CCursor, CCursorRange, CharIndex};
use egui::text_edit::{TextEditOutput, TextEditState};
use egui::{
    Atom, Button, Event, EventFilter, Id, IdSalt, InputState, Key, LayerId, Modifiers, Popup, PopupKind, RectAlign, ScrollArea, SurrenderFocusOn,
    TextEdit, Ui, vec2,
};

/// What the line is to say for a person, and the address that takes them off the suggestions.
pub(crate) struct Offer {
    pub row: egui::Suggestion,
    pub email: String,
}

/// What [`show`] did this pass.
pub(crate) struct Output {
    pub text_edit: TextEditOutput,
    /// The suggestion taken (Enter, Tab or a click).
    pub accepted: Option<egui::Suggestion>,
    /// The address of the person taken off the suggestions (the ×, Shift+Delete, Shift+Backspace).
    pub removed: Option<String>,
    pub is_open: bool,
}

/// Kept between passes, as egui's list keeps it.
#[derive(Clone, Default)]
struct State {
    selected: usize,
    selected_word: String,
    open: bool,
    dismissed_word: Option<String>,
}

#[derive(Default)]
struct Keys {
    down: usize,
    up: usize,
    accept: bool,
    dismiss: bool,
    remove: bool,
}

/// The layer the list is drawn on, under the line `id`.
pub(crate) fn layer(id: Id) -> LayerId {
    LayerId::new(PopupKind::Popup.order(), id.with("completion_popup"))
}

/// The salt of the room at a row's right where its × goes.
fn x_salt() -> IdSalt {
    IdSalt::new("recipient_popup_remove")
}

/// The line `text_edit`, given the id `id`, and under it the list `suggest` gives for the word at
/// the cursor (the text after the last character `boundary` says ends one), placed at `align`.
pub(crate) fn show(
    ui: &mut Ui,
    id: Id,
    text_edit: TextEdit<'_>,
    boundary: impl Fn(char) -> bool,
    align: RectAlign,
    suggest: impl FnOnce(&egui::CompletionQuery<'_>) -> Vec<Offer>,
) -> Output {
    let state_id = id.with("recipient_popup");
    let mut state: State = ui.data(|d| d.get_temp(state_id)).unwrap_or_default();

    let mut keys = Keys::default();
    if state.open {
        ui.input_mut(|input| {
            keys.down = consume(input, Key::ArrowDown, Modifiers::NONE);
            keys.up = consume(input, Key::ArrowUp, Modifiers::NONE);
            keys.accept = 0 < consume(input, Key::Enter, Modifiers::NONE) + consume(input, Key::Tab, Modifiers::NONE);
            keys.dismiss = 0 < consume(input, Key::Escape, Modifiers::NONE);
            keys.remove = 0 < consume(input, Key::Delete, Modifiers::SHIFT) + consume(input, Key::Backspace, Modifiers::SHIFT);
        });
    }

    let filter = text_edit.get_event_filter();
    let text_edit = text_edit.id(id).event_filter(EventFilter { tab: filter.tab || state.open, escape: filter.escape || state.open, ..filter });

    // A click on the list leaves the keyboard in the line.
    let popup_id = id.with("completion_popup");
    let pointer_on_popup = state.open && ui.ctx().pointer_interact_pos().and_then(|pos| ui.ctx().layer_id_at(pos)) == Some(layer(id));
    let surrender = ui.ctx().options(|o| o.input_options.surrender_focus_on);
    if pointer_on_popup {
        ui.ctx().options_mut(|o| o.input_options.surrender_focus_on = SurrenderFocusOn::Never);
    }
    let (output, text) = text_edit.show_returning_text(ui);
    ui.ctx().options_mut(|o| o.input_options.surrender_focus_on = surrender);
    let response = output.response.response.clone();

    let cursor = output.cursor_range.map_or_else(|| text.as_str().chars().count(), |range| range.primary.index.0);
    let word_range = word_before(text.as_str(), cursor, &boundary);
    let word = text.char_range(word_range.clone()).to_owned();

    if keys.dismiss {
        state.dismissed_word = Some(word.clone());
    }
    let mut offers = if state.dismissed_word.as_deref() == Some(word.as_str()) {
        Vec::new()
    } else {
        suggest(&egui::CompletionQuery { text: text.as_str(), word: &word, word_range: word_range.clone() })
    };
    if state.selected_word != word {
        state.selected = 0;
        state.selected_word.clone_from(&word);
    }
    if !offers.is_empty() {
        let len = offers.len();
        state.selected = (state.selected + keys.down + (len - keys.up % len)) % len;
    }

    let mut removed = None;
    if keys.remove && state.selected < offers.len() {
        removed = Some(offers.remove(state.selected).email);
    }
    let mut accepted_index = (keys.accept && !offers.is_empty()).then_some(state.selected);
    let is_open = response.has_focus() && !offers.is_empty() && accepted_index.is_none();

    let picked = Popup::from_response(&response)
        .id(popup_id)
        .kind(PopupKind::Popup)
        .open(is_open)
        .align(align)
        .align_alternatives(&[align.flipped_y()])
        .width(response.rect.width())
        .show(|ui| {
            ScrollArea::vertical()
                .max_height(200.0)
                .show(ui, |ui| {
                    let moved = ui.input(|i| i.pointer.is_moving());
                    let mut clicked = None;
                    let mut removing = None;
                    for (i, offer) in offers.iter().enumerate() {
                        let chosen = i == state.selected;
                        let mut content = offer.row.content.clone();
                        content.push_right(Atom::custom(x_salt(), vec2(16.0, 16.0)));
                        let row = Button::selectable(chosen, content).min_size(vec2(ui.available_width(), 0.0)).atom_ui(ui);
                        let room = row.rect(x_salt());
                        let row = row.response;
                        if chosen && keys.down != keys.up {
                            row.scroll_to_me(None);
                        }
                        if row.hovered() && moved {
                            state.selected = i;
                        }
                        // The × of the row chosen: drawn over the row, so a click on it is its own.
                        if chosen && let Some(room) = room {
                            let x = ui.place(room, Button::new(egui::RichText::new("×").weak()).frame(false).small());
                            if x.clicked() {
                                removing = Some(i);
                            } else if row.clicked() {
                                clicked = Some(i);
                            }
                            x.on_hover_text(tl!("Remove from suggestions (Shift+Delete)"));
                            continue;
                        }
                        if row.clicked() {
                            clicked = Some(i);
                        }
                    }
                    (clicked, removing)
                })
                .inner
        })
        .map(|inner| inner.inner);

    if let Some((clicked, removing)) = picked {
        if let Some(i) = removing.filter(|&i| i < offers.len()) {
            removed = Some(offers.remove(i).email);
        } else if clicked.is_some() {
            accepted_index = clicked;
        }
    }
    if removed.is_some() {
        state.selected = state.selected.min(offers.len().saturating_sub(1));
        ui.ctx().request_repaint();
    }

    let accepted = accepted_index.filter(|&i| i < offers.len()).map(|i| offers.swap_remove(i).row);
    if let Some(accepted) = &accepted {
        text.delete_char_range(word_range.clone());
        let mut at = CCursor::new(word_range.start);
        text.insert_text_at(&mut at, &accepted.insert, usize::MAX);
        let mut edit = TextEditState::load(ui.ctx(), id).unwrap_or_default();
        edit.cursor.set_char_range(Some(CCursorRange::one(at)));
        edit.store(ui.ctx(), id);
        state.dismissed_word = None;
        state.selected = 0;
    }

    state.open = is_open;
    ui.data_mut(|d| d.insert_temp(state_id, state));
    Output { text_edit: output, accepted, removed, is_open }
}

/// Takes the presses of `key` with exactly `modifiers` held, and counts them.
fn consume(input: &mut InputState, key: Key, modifiers: Modifiers) -> usize {
    let mut count = 0;
    input.events.retain(|event| {
        let hit = matches!(event, Event::Key { key: k, modifiers: m, pressed: true, .. } if *k == key && m.matches_exact(modifiers));
        count += usize::from(hit);
        !hit
    });
    count
}

/// The characters of the word that ends at `cursor`.
fn word_before(text: &str, cursor: usize, boundary: &dyn Fn(char) -> bool) -> std::ops::Range<CharIndex> {
    let start = text.chars().take(cursor).enumerate().filter(|&(_, c)| boundary(c)).last().map_or(0, |(i, _)| i + 1);
    CharIndex(start)..CharIndex(cursor)
}
