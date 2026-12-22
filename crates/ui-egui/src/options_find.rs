// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The search box of File › Options (#3167): what is typed there leaves the settings whose words
//! match, under their section's heading. Nothing of it is kept: Options opens with the box empty.

use egui::Ui;

use crate::theme::Tokens;

/// The most characters the box takes.
const QUERY_MAX: usize = 100;

/// What is typed, and the last frame the page was drawn in: a page not drawn in the frame before
/// has just been opened.
#[derive(Clone, Default)]
struct Typed {
    text: String,
    seen: u64,
}

fn slot() -> egui::Id {
    egui::Id::unique("options_find")
}

/// Which settings the page shows. Every setting asks [`Finder::shows`] before it is drawn.
#[derive(Default)]
pub(crate) struct Finder {
    /// What is typed, as it is typed.
    query: String,
    /// Its words in lower case: a setting has to have them all.
    words: Vec<String>,
    /// The section being drawn.
    section: String,
    /// Its heading waits for the first of its settings that is shown.
    heading_due: bool,
    any: bool,
    /// Escape was pressed in the empty box: the owner is done with the page.
    pub(crate) leave: bool,
}

impl Finder {
    pub(crate) fn new(query: &str) -> Self {
        Self { query: query.trim().to_string(), words: query.split_whitespace().map(str::to_lowercase).collect(), ..Self::default() }
    }

    /// The box itself, with the keyboard in it when the page opens. `whole` empties it first, for
    /// a command that leads to one place of the page.
    pub(crate) fn field(ui: &mut Ui, whole: bool) -> Self {
        let frame = ui.ctx().cumulative_frame_nr();
        let kept = ui.data(|data| data.get_temp::<Typed>(slot()));
        let opened = kept.as_ref().is_none_or(|typed| frame.saturating_sub(typed.seen) > 1);
        let mut text = kept.filter(|_| !opened && !whole).map(|typed| typed.text).unwrap_or_default();
        let mut leave = false;
        crate::rtl::line(ui, |ui| {
            let width = (ui.available_width() - 90.0).clamp(120.0, 420.0);
            // (Escape is the box's, so egui must not take the keyboard from it on that key.)
            let keys = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, tab: false, escape: true };
            let edit = egui::TextEdit::singleline(&mut text)
                .id(slot().with("field"))
                .event_filter(keys)
                .hint_text(tl!("Search options"))
                .char_limit(QUERY_MAX)
                .desired_width(width);
            let field = crate::text_menu::field(ui.add(edit));
            if opened {
                field.request_focus();
            }
            // Escape empties the box; in an empty one it closes the page, as it does elsewhere on it.
            let escaped = crate::keys::take_escape_in(ui.ctx(), ui.layer_id(), field.id);
            leave = escaped && text.is_empty();
            if !text.is_empty() && (ui.button(tl!("Clear")).clicked() || escaped) {
                text.clear();
                field.request_focus();
            }
        });
        let find = Self { leave, ..Self::new(&text) };
        ui.data_mut(|data| data.insert_temp(slot(), Typed { text, seen: frame }));
        find
    }

    /// A section starts. While searching, its heading is drawn with its first setting that matches.
    pub(crate) fn section(&mut self, ui: &mut Ui, title: &str, t: &Tokens) {
        self.section = title.to_string();
        self.heading_due = !self.words.is_empty();
        if !self.heading_due {
            crate::backstage::section(ui, title, t);
        }
    }

    /// Whether the words typed are all among `texts` (a setting's label, what it says on hover,
    /// other words for it) or in its section's name.
    fn matches(&self, texts: &[&str]) -> bool {
        if self.words.is_empty() {
            return true;
        }
        let mut hay = self.section.to_lowercase();
        for text in texts {
            hay.push('\n');
            hay.push_str(&text.to_lowercase());
        }
        self.words.iter().all(|word| hay.contains(word.as_str()))
    }

    /// Whether the setting `texts` describe is to be drawn; the caller draws it when it is.
    pub(crate) fn shows(&mut self, ui: &mut Ui, texts: &[&str]) -> bool {
        if !self.matches(texts) {
            return false;
        }
        self.any = true;
        if std::mem::take(&mut self.heading_due) {
            crate::backstage::section(ui, &self.section, &Tokens::get(ui.ctx()));
        }
        true
    }

    /// A labelled row, when its label or `more` matches.
    pub(crate) fn row(&mut self, ui: &mut Ui, label: &str, more: &[&str], add: impl FnOnce(&mut Ui)) {
        if self.shows(ui, &[&[label], more].concat()) {
            crate::backstage::row(ui, label, add);
        }
    }

    /// The end of the page: says so when nothing matched.
    pub(crate) fn finish(&self, ui: &mut Ui, t: &Tokens) {
        if !self.any {
            let said = crate::i18n::fmt(tl!("No options match \"{query}\"."), &[("query", &self.query)]);
            ui.label(egui::RichText::new(said).color(t.text_dim));
        }
    }
}
