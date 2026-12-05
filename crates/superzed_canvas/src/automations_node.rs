//! Fasce di controllo delle Automazioni: una sopra ogni chat della colonna delle
//! Automazioni del kanban, che le disegna (`kanban_node`).
use crate::canvas_view::AutomationRow;
use crate::canvas_view::CanvasView;
use gpui::{AnyElement, App, FontWeight, IntoElement, MouseButton, Point, WeakEntity, px};
use ui::{Button, Label, LabelSize, Tooltip, prelude::*};

/// Testo e colore dello stato di un'automazione nella fascia.
pub fn run_status(row: &AutomationRow) -> (String, Color) {
    if row.waiting_input {
        return ("Waiting for input".to_string(), Color::Warning);
    }
    if row.running {
        return ("Running".to_string(), Color::Accent);
    }
    let Some(outcome) = &row.last_outcome else {
        return ("Never run".to_string(), Color::Muted);
    };
    let text = match &row.last_run {
        Some(when) => format!("Last: {outcome}, {when}"),
        None => format!("Last: {outcome}"),
    };
    (text, if row.failed { Color::Error } else { Color::Muted })
}

/// Perche' «Esegui ora» e' disabilitato (il tooltip), se lo e'.
pub fn run_now_blocked(row: &AutomationRow) -> Option<&'static str> {
    if row.waiting_input {
        Some("Waiting for input")
    } else if row.running {
        Some("Already running")
    } else {
        None
    }
}

/// Fascia di controllo sopra una chat: nome, frequenza, prossima esecuzione, esito, Esegui
/// ora, Pausa/Riprendi e Modifica. `origin`: l'origine del kanban; `title_bar`: l'altezza
/// in px della barra del titolo del nodo, sotto cui parte il suo contenuto.
pub(crate) fn band(
    canvas: &WeakEntity<CanvasView>,
    row: AutomationRow,
    origin: Point<f32>,
    zoom: f32,
    title_bar: f32,
    cx: &App,
) -> AnyElement {
    let node = row.node;
    let colors = cx.theme().colors();
    let (status, status_color) = run_status(&row);
    let (next, next_color) = match &row.next {
        Ok(s) => (s.clone(), Color::Default),
        Err(e) => (e.clone(), Color::Error),
    };
    let run = {
        let canvas = canvas.clone();
        Button::new(("superzed-automation-run", node.0 as usize), "Run now")
            .disabled(run_now_blocked(&row).is_some())
            .when_some(run_now_blocked(&row), |b, why| b.tooltip(Tooltip::text(why)))
            .on_click(move |_, _, cx| {
                canvas.update(cx, |c, cx| c.run_automation_now(node, cx)).ok();
            })
    };
    let pause = {
        let canvas = canvas.clone();
        Button::new(("superzed-automation-pause", node.0 as usize), if row.paused { "Resume" } else { "Pause" })
            .on_click(move |_, _, cx| {
                canvas.update(cx, |c, cx| c.toggle_automation_pause(node, cx)).ok();
            })
    };
    let edit = {
        let canvas = canvas.clone();
        Button::new(("superzed-automation-edit", node.0 as usize), "Edit").on_click(move |_, window, cx| {
            canvas.update(cx, |c, cx| c.edit_automation(node, window, cx)).ok();
        })
    };
    v_flex()
        .debug_selector(move || format!("superzed-automation-band-{}", node.0))
        .absolute()
        .left(px((row.band.x - origin.x) * zoom))
        .top(px((row.band.y - origin.y) * zoom - title_bar))
        .w(px(row.width * zoom))
        .h(px(row.height * zoom))
        .overflow_hidden()
        .px_2()
        .py_1()
        .gap_1()
        .justify_center()
        .rounded_md()
        .border_1()
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        // i click sui pulsanti non selezionano ne' trascinano il kanban
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            h_flex()
                .gap_2()
                .min_w(px(0.))
                .child(Label::new(row.name).size(LabelSize::Large).weight(FontWeight::BOLD).truncate())
                .child(Label::new(row.schedule).color(Color::Muted))
                .child(div().flex_1())
                .child(div().debug_selector(move || format!("superzed-automation-run-{}", node.0)).child(run))
                .child(div().debug_selector(move || format!("superzed-automation-pause-{}", node.0)).child(pause))
                .child(div().debug_selector(move || format!("superzed-automation-edit-{}", node.0)).child(edit)),
        )
        .child(
            h_flex()
                .gap_3()
                .min_w(px(0.))
                .child(Label::new(next).color(next_color).truncate())
                .child(Label::new(status).color(status_color).truncate()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NodeId;

    fn row() -> AutomationRow {
        AutomationRow {
            node: NodeId(1),
            name: "Log".into(),
            schedule: "4h".into(),
            next: Ok("next: today 13:00".into()),
            last_outcome: None,
            failed: false,
            last_run: None,
            paused: false,
            running: false,
            waiting_input: false,
            band: gpui::point(0., 0.),
            width: 800.,
            height: 96.,
        }
    }

    #[test]
    fn status_text_and_color() {
        assert_eq!(run_status(&row()), ("Never run".to_string(), Color::Muted));
        let ok = AutomationRow { last_outcome: Some("succeeded".into()), last_run: Some("today 09:00".into()), ..row() };
        assert_eq!(run_status(&ok), ("Last: succeeded, today 09:00".to_string(), Color::Muted));
        let failed = AutomationRow {
            last_outcome: Some("failed (claude not responding)".into()),
            failed: true,
            last_run: Some("yesterday 18:30".into()),
            ..row()
        };
        assert_eq!(run_status(&failed), ("Last: failed (claude not responding), yesterday 18:30".to_string(), Color::Error));
        let no_time = AutomationRow { last_outcome: Some("succeeded".into()), ..row() };
        assert_eq!(run_status(&no_time).0, "Last: succeeded");
        let running = AutomationRow { running: true, ..ok.clone() };
        assert_eq!(run_status(&running), ("Running".to_string(), Color::Accent));
        let waiting = AutomationRow { running: true, waiting_input: true, ..ok };
        assert_eq!(run_status(&waiting), ("Waiting for input".to_string(), Color::Warning));
    }

    #[test]
    fn run_now_is_disabled_while_running_or_waiting() {
        assert_eq!(run_now_blocked(&row()), None);
        assert_eq!(run_now_blocked(&AutomationRow { running: true, ..row() }), Some("Already running"));
        assert_eq!(run_now_blocked(&AutomationRow { waiting_input: true, ..row() }), Some("Waiting for input"));
        assert_eq!(run_now_blocked(&AutomationRow { running: true, waiting_input: true, ..row() }), Some("Waiting for input"));
    }
}
