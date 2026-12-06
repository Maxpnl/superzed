//! Chat claude salvata che all'avvio non parte: mostra lo storico del transcript e si
//! sveglia con un clic o con Invio (`CanvasView::wake_chat`). Cosi' aprire un progetto non lancia
//! un processo claude per ogni chat.
use crate::node::NodeContent;
use gpui::{
    AnyView, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, Render, ScrollHandle,
    SharedString, Task, Window, div, px, relative,
};
use markdown::{Markdown, MarkdownElement, MarkdownStyle};
use settings::Settings;
use std::{path::PathBuf, time::SystemTime};
use terminal::terminal_settings::TerminalSettings;
use theme_settings::ThemeSettings;
use superzed_sessions::{
    SavedSession,
    launch::transcript_path,
    transcript::{Role, TranscriptMessage, load_transcript_info},
};
use ui::{Label, LabelSize, prelude::*, utils::WithRemSize};

#[derive(Clone, Debug, PartialEq)]
pub enum DormantChatEvent {
    /// Clic sul corpo o Invio: il canvas avvia claude.
    Wake,
    /// Lettura del transcript finita (anche se non c'e'): titolo e data sono disponibili.
    Loaded,
}

/// Un elemento dello storico: gli strumenti di fila sono raggruppati in una riga.
#[derive(Clone, Debug, PartialEq)]
pub enum HistoryItem {
    User(String),
    Assistant(String),
    Tools(Vec<String>),
}

pub fn group_tools(messages: &[TranscriptMessage]) -> Vec<HistoryItem> {
    let mut items: Vec<HistoryItem> = Vec::new();
    for message in messages {
        match message.role {
            Role::User => items.push(HistoryItem::User(message.text.clone())),
            Role::Assistant => items.push(HistoryItem::Assistant(message.text.clone())),
            Role::Tool => match items.last_mut() {
                Some(HistoryItem::Tools(names)) => names.push(message.text.clone()),
                _ => items.push(HistoryItem::Tools(vec![message.text.clone()])),
            },
        }
    }
    items
}

/// Riga dello storico pronta da disegnare.
enum Entry {
    User(SharedString),
    /// Un'entita' `Markdown` per risposta, creata una volta a fine lettura: ricrearla a ogni
    /// disegno rifarebbe il parsing.
    Assistant(Entity<Markdown>),
    Tools(SharedString),
}

/// Sotto questa distanza (px) tra pressione e rilascio il gesto e' un clic, non un trascinamento.
const CLICK_SLOP: f32 = 4.;

pub struct DormantChatView {
    focus: FocusHandle,
    /// Dati salvati del nodo, riscritti invariati (salvo la fase, se la card si sposta).
    data: serde_json::Value,
    saved: SavedSession,
    /// `None` finche' il transcript si legge in background.
    messages: Option<Vec<TranscriptMessage>>,
    entries: Vec<Entry>,
    /// Dove e' stato premuto il tasto sinistro: il rilascio decide se era un clic.
    press: Option<Point<Pixels>>,
    /// Storico agganciato in fondo finche' l'utente non scorre: il Markdown si analizza in
    /// background e il contenuto cresce dopo il primo layout.
    pinned: bool,
    _markdown_watch: Vec<gpui::Subscription>,
    title: Option<String>,
    modified: Option<SystemTime>,
    scroll: ScrollHandle,
    zoom: f32,
    _load: Task<()>,
}

impl EventEmitter<DormantChatEvent> for DormantChatView {}

impl DormantChatView {
    /// `config_dir`: quella dell'account salvato, dove sta il transcript.
    pub fn new(data: serde_json::Value, config_dir: PathBuf, cx: &mut Context<Self>) -> Self {
        let saved = SavedSession::from_data(&data);
        let session_id = saved.session_id.clone();
        let load = cx.spawn(async move |this, cx| {
            let info = cx
                .background_spawn(async move {
                    session_id
                        .and_then(|id| transcript_path(&config_dir, &id))
                        .map(|path| load_transcript_info(&path))
                        .unwrap_or_default()
                })
                .await;
            this.update(cx, |this, cx| {
                this.entries = group_tools(&info.messages)
                    .into_iter()
                    .map(|item| match item {
                        HistoryItem::User(text) => Entry::User(text.into()),
                        HistoryItem::Assistant(text) => {
                            Entry::Assistant(cx.new(|cx| Markdown::new(text.into(), None, None, cx)))
                        }
                        HistoryItem::Tools(names) => Entry::Tools(names.join(", ").into()),
                    })
                    .collect();
                this.messages = Some(info.messages);
                this._markdown_watch = this
                    .entries
                    .iter()
                    .filter_map(|entry| match entry {
                        Entry::Assistant(markdown) => Some(cx.observe(markdown, |this, markdown, cx| {
                            // a parsing finito il contenuto e' cresciuto: riapplica il fondo
                            if this.pinned && !markdown.read(cx).is_parsing() {
                                this.scroll.scroll_to_bottom();
                                cx.notify();
                            }
                        })),
                        _ => None,
                    })
                    .collect();
                this.title = info.title;
                this.modified = info.modified;
                // il layout del contenuto nuovo arriva al prossimo disegno: il flag si applica li'
                this.scroll.scroll_to_bottom();
                cx.emit(DormantChatEvent::Loaded);
                cx.notify();
            })
            .ok();
        });
        Self { focus: cx.focus_handle(), data, saved, messages: None, entries: Vec::new(), press: None, pinned: true, _markdown_watch: Vec::new(), title: None, modified: None, scroll: ScrollHandle::new(), zoom: 1., _load: load }
    }

    pub fn data(&self) -> &serde_json::Value {
        &self.data
    }

    pub fn saved(&self) -> &SavedSession {
        &self.saved
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub fn modified(&self) -> Option<SystemTime> {
        self.modified
    }

    pub fn is_loaded(&self) -> bool {
        self.messages.is_some()
    }

    pub fn messages(&self) -> Option<&[TranscriptMessage]> {
        self.messages.as_deref()
    }

    /// Spostamento a mano della card: la fase salvata segue.
    pub fn set_phase(&mut self, phase: superzed_sessions::Phase, cx: &mut Context<Self>) {
        self.saved.phase = phase;
        if !self.data.is_object() {
            self.data = serde_json::json!({});
        }
        if let (Some(object), Ok(value)) = (self.data.as_object_mut(), serde_json::to_value(phase)) {
            object.insert("phase".into(), value);
        }
        cx.notify();
    }

    /// Font dello storico: quello del terminale, per lo zoom del canvas.
    fn font(&self, cx: &App) -> HistoryFont {
        let theme_settings = ThemeSettings::get_global(cx);
        let terminal = TerminalSettings::get_global(cx);
        let base = terminal
            .font_size
            .map(|size| theme_settings::adjusted_font_size(size, cx))
            .unwrap_or_else(|| theme_settings.buffer_font_size(cx));
        let family = terminal
            .font_family
            .as_ref()
            .map_or_else(|| theme_settings.buffer_font.family.clone(), |name| name.0.clone().into());
        HistoryFont {
            family,
            size: (base * self.zoom).max(px(1.)),
            line_height: terminal.line_height.value(),
        }
    }

    fn markdown_style(font: &HistoryFont, window: &Window, cx: &App) -> MarkdownStyle {
        let mut style = MarkdownStyle::themed(markdown::MarkdownFont::Editor, window, cx);
        style.base_text_style.font_family = font.family.clone();
        style.base_text_style.font_size = font.size.into();
        style.base_text_style.line_height = relative(font.line_height);
        style.code_block.text.font_size = Some(font.size.into());
        style.inline_code.font_size = Some(font.size.into());
        // niente selezione ne' link: il testo non si seleziona e il clic sveglia la chat
        style.prevent_mouse_interaction = true;
        style
    }

    fn entry_row(&self, ix: usize, entry: &Entry, font: &HistoryFont, markdown_style: &MarkdownStyle, cx: &App) -> gpui::AnyElement {
        let colors = cx.theme().colors();
        let label = |text: &'static str, color: gpui::Hsla| {
            div().text_size(font.size * 0.8).font_weight(FontWeight::BOLD).text_color(color).child(text)
        };
        match entry {
            Entry::Tools(names) => div()
                .id(("superzed-dormant-tools", ix))
                .text_size(font.size * 0.85)
                .text_color(colors.text_muted)
                .child(names.clone())
                .into_any_element(),
            Entry::User(text) => v_flex()
                .id(("superzed-dormant-message", ix))
                .gap_1()
                .child(label("You", colors.text_muted))
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .bg(colors.element_background)
                        .text_color(colors.text)
                        .child(text.clone()),
                )
                .into_any_element(),
            Entry::Assistant(markdown) => v_flex()
                .id(("superzed-dormant-message", ix))
                .gap_1()
                .child(label("Claude", colors.text_accent))
                .child(MarkdownElement::new(markdown.clone(), markdown_style.clone()))
                .into_any_element(),
        }
    }
}

struct HistoryFont {
    family: gpui::SharedString,
    size: Pixels,
    line_height: f32,
}

impl Focusable for DormantChatView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DormantChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors();
        let history = match &self.messages {
            None => div().flex_1().flex().items_center().justify_center().child(Label::new("Loading…").color(Color::Muted)),
            Some(messages) if messages.is_empty() => {
                div().flex_1().flex().items_center().justify_center().child(Label::new("No messages yet").color(Color::Muted))
            }
            Some(_) => {
                let font = self.font(cx);
                let markdown_style = Self::markdown_style(&font, window, cx);
                div().flex_1().min_h_0().child(
                    v_flex()
                        .id("superzed-dormant-history")
                        .debug_selector(|| "superzed-dormant-history".into())
                        .size_full()
                        .track_scroll(&self.scroll)
                        .overflow_y_scroll()
                        .on_scroll_wheel(cx.listener(|this, _, _, _| this.pinned = false))
                        .px_4()
                        .py_3()
                        .gap_4()
                        .font_family(font.family.clone())
                        .text_size(font.size)
                        .line_height(relative(font.line_height))
                        .children(self.entries.iter().enumerate().map(|(ix, e)| self.entry_row(ix, e, &font, &markdown_style, cx))),
                )
            }
        };
        let bar = h_flex()
            .flex_none()
            .px_2()
            .py_1()
            .gap_2()
            .justify_center()
            .border_t_1()
            .border_color(colors.border)
            .bg(colors.title_bar_background)
            .child(Label::new("Paused · click to resume").size(LabelSize::Small).color(Color::Muted));
        WithRemSize::new(window.rem_size() * self.zoom).size_full().child(
            v_flex()
                .key_context("SuperzedDormantChat")
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" && !event.keystroke.modifiers.modified() {
                        cx.stop_propagation();
                        cx.emit(DormantChatEvent::Wake);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, _| this.press = Some(event.position)),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseUpEvent, _, cx| {
                        let Some(start) = this.press.take() else { return };
                        let dx = f32::from(event.position.x - start.x);
                        let dy = f32::from(event.position.y - start.y);
                        if (dx * dx + dy * dy).sqrt() < CLICK_SLOP {
                            cx.emit(DormantChatEvent::Wake);
                        }
                    }),
                )
                .size_full()
                .bg(colors.panel_background)
                .child(history)
                .child(bar),
        )
    }
}

/// Contenuto del nodo di una chat claude addormentata.
pub struct DormantChatNode {
    view: Entity<DormantChatView>,
}

impl DormantChatNode {
    pub fn new(view: Entity<DormantChatView>) -> Self {
        Self { view }
    }
}

impl NodeContent for DormantChatNode {
    fn view(&self) -> AnyView {
        self.view.clone().into()
    }

    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.view.focus_handle(cx)
    }

    fn set_font_zoom(&self, zoom: f32, cx: &mut App) {
        self.view.update(cx, |view, cx| {
            view.zoom = zoom;
            cx.notify();
        });
    }

    fn save_data(&self, cx: &App) -> serde_json::Value {
        self.view.read(cx).data.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(role: Role, text: &str) -> TranscriptMessage {
        TranscriptMessage { role, text: text.into() }
    }

    #[test]
    fn consecutive_tools_are_grouped_in_one_row() {
        let messages = [
            message(Role::User, "a"),
            message(Role::Tool, "Read"),
            message(Role::Tool, "Edit"),
            message(Role::Assistant, "b"),
            message(Role::Tool, "Bash"),
        ];
        assert_eq!(
            group_tools(&messages),
            vec![
                HistoryItem::User("a".into()),
                HistoryItem::Tools(vec!["Read".into(), "Edit".into()]),
                HistoryItem::Assistant("b".into()),
                HistoryItem::Tools(vec!["Bash".into()]),
            ]
        );
    }
}
