//! Chat claude salvata che all'avvio non parte: mostra lo storico del transcript e un
//! pulsante per svegliarla (`CanvasView::wake_chat`). Cosi' aprire un progetto non lancia
//! un processo claude per ogni chat.
use crate::node::NodeContent;
use gpui::{
    AnyView, App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent,
    Render, ScrollHandle, SharedString, Task, Window, div,
};
use std::{path::PathBuf, time::SystemTime};
use superzed_sessions::{
    SavedSession,
    launch::transcript_path,
    transcript::{Role, TranscriptMessage, load_transcript_info},
};
use ui::{Button, ButtonStyle, Label, LabelSize, prelude::*, utils::WithRemSize};

#[derive(Clone, Debug, PartialEq)]
pub enum DormantChatEvent {
    /// Resume o Invio: il canvas avvia claude.
    Wake,
    /// Lettura del transcript finita (anche se non c'e'): titolo e data sono disponibili.
    Loaded,
}

pub struct DormantChatView {
    focus: FocusHandle,
    /// Dati salvati del nodo, riscritti invariati (salvo la fase, se la card si sposta).
    data: serde_json::Value,
    saved: SavedSession,
    /// `None` finche' il transcript si legge in background.
    messages: Option<Vec<TranscriptMessage>>,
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
                this.messages = Some(info.messages);
                this.title = info.title;
                this.modified = info.modified;
                // il layout del contenuto nuovo arriva al prossimo disegno: il flag si applica li'
                this.scroll.scroll_to_bottom();
                cx.emit(DormantChatEvent::Loaded);
                cx.notify();
            })
            .ok();
        });
        Self { focus: cx.focus_handle(), data, saved, messages: None, title: None, modified: None, scroll: ScrollHandle::new(), zoom: 1., _load: load }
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

    fn message_row(&self, ix: usize, message: &TranscriptMessage, cx: &App) -> gpui::AnyElement {
        let colors = cx.theme().colors();
        let text = SharedString::from(message.text.clone());
        match message.role {
            Role::Tool => Label::new(format!("Used {text}")).size(LabelSize::Small).color(Color::Muted).into_any_element(),
            Role::User => div()
                .id(("superzed-dormant-message", ix))
                .px_2()
                .py_1()
                .rounded_md()
                .bg(colors.element_background)
                .text_color(colors.text)
                .child(text)
                .into_any_element(),
            Role::Assistant => {
                div().id(("superzed-dormant-message", ix)).px_2().text_color(colors.text).child(text).into_any_element()
            }
        }
    }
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
            Some(messages) => div().flex_1().min_h_0().child(
                v_flex()
                    .id("superzed-dormant-history")
                    .debug_selector(|| "superzed-dormant-history".into())
                    .size_full()
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .py_2()
                    .gap_2()
                    .children(messages.iter().enumerate().map(|(ix, message)| self.message_row(ix, message, cx))),
            ),
        };
        let bar = h_flex()
            .flex_none()
            .px_2()
            .py_1()
            .gap_2()
            .justify_between()
            .border_t_1()
            .border_color(colors.border)
            .bg(colors.title_bar_background)
            .child(Label::new("Paused to save memory").color(Color::Muted))
            .child(
                Button::new("superzed-dormant-resume", "Resume")
                    .style(ButtonStyle::Filled)
                    .label_size(LabelSize::Default)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DormantChatEvent::Wake))),
            );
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
