//! Registro dei canvas aperti (uno per workspace) e instradamento delle attese del
//! canale `wait` (la chiave del nodo dice quale canvas ha la chat).
use crate::CanvasView;
use gpui::{App, Entity, Global, WeakEntity};

#[derive(Default)]
struct CanvasRegistry(Vec<WeakEntity<CanvasView>>);
impl Global for CanvasRegistry {}

pub fn register(canvas: WeakEntity<CanvasView>, cx: &mut App) {
    let registry = cx.default_global::<CanvasRegistry>();
    registry.0.retain(|c| c.upgrade().is_some());
    registry.0.push(canvas);
}

pub fn canvases(cx: &App) -> Vec<Entity<CanvasView>> {
    cx.try_global::<CanvasRegistry>()
        .map(|r| r.0.iter().filter_map(|c| c.upgrade()).collect())
        .unwrap_or_default()
}

/// Attesa del canale `wait`: al primo canvas che ha la chat; nessuno → una riga d'errore.
pub fn route_wait(key: &str, payload: serde_json::Value, reply: superzed_ipc::IpcReply, cx: &mut App) {
    for canvas in canvases(cx) {
        if canvas.update(cx, |c, cx| c.request_wait(key, payload.clone(), reply.clone(), cx)) {
            return;
        }
    }
    reply.send("error: this chat does not belong to an open project");
}
