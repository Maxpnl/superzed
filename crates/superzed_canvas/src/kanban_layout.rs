//! Layout del kanban: dove stanno le chat agganciate e quanto e' grande il kanban.
//! La prima colonna e' quella delle Automazioni (una fascia di controllo sopra ogni
//! chat), poi una colonna per fase. Puro: dalle fasi delle chat e dalla dimensione delle
//! chat (del kanban), niente GPUI a parte i tipi geometrici.
use crate::model::NodeId;
use gpui::{Point, Size, point, size};
use superzed_sessions::Phase;

/// La colonna delle Automazioni e una colonna per fase.
pub const COLUMNS: usize = Phase::ALL.len() + 1;

/// Dimensione delle chat agganciate di un kanban nuovo (o senza `chat_size` salvato).
pub const DEFAULT_CHAT_SIZE: Size<f32> = Size { width: 800., height: 560. };
/// Le chat agganciate non scendono sotto questa dimensione (resize del kanban).
pub const MIN_CHAT_SIZE: Size<f32> = Size { width: 400., height: 260. };
pub const GAP: f32 = 16.;
/// Intestazione del kanban (barra del titolo compresa), in rem: 64 px a 16 px di rem. In
/// rem perche' con un font dell'interfaccia grande la fascia fra la barra del titolo e le
/// chat contenga il testo delle intestazioni delle colonne.
pub const KANBAN_HEADER_REMS: f32 = 4.;
/// Altezza della fascia di controllo sopra ogni chat delle Automazioni, in rem (96 px a
/// 16 px di rem): il testo della fascia segue il font dell'interfaccia e non viene tagliato.
pub const AUTOMATION_BAND_REMS: f32 = 6.;

/// Misure del kanban che seguono il rem, in coordinate del canvas: le stesse per il
/// layout (posizioni, resize, zoom sulla colonna) e per il disegno.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub header: f32,
    pub band: f32,
}

impl Metrics {
    pub fn for_rem(rem: f32) -> Self {
        Self { header: KANBAN_HEADER_REMS * rem, band: AUTOMATION_BAND_REMS * rem }
    }
}

/// Una colonna del kanban.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Automations,
    Phase(Phase),
}

#[derive(Clone, Debug, PartialEq)]
pub struct KanbanLayout {
    pub size: Size<f32>,
    /// Tutte le chat agganciate, anche quelle delle Automazioni.
    pub positions: Vec<(NodeId, Point<f32>)>,
    /// Fascia di controllo di ogni chat delle Automazioni (la chat sta subito sotto).
    pub bands: Vec<(NodeId, Point<f32>)>,
}

/// Indice della colonna di una fase: le Automazioni sono la colonna 0.
fn column_index(phase: Phase) -> usize {
    1 + Phase::ALL.iter().position(|p| *p == phase).unwrap_or(0)
}

/// Larghezza di una colonna: una chat e un margine per lato.
pub fn column_width(chat_size: Size<f32>) -> f32 {
    chat_size.width + 2. * GAP
}

pub fn column_origin(kanban_origin: Point<f32>, phase: Phase, chat_size: Size<f32>) -> Point<f32> {
    point(kanban_origin.x + column_index(phase) as f32 * column_width(chat_size), kanban_origin.y)
}

fn phases_height(rows: usize, chat_size: Size<f32>, m: Metrics) -> f32 {
    m.header + rows.max(1) as f32 * (chat_size.height + GAP) + GAP
}

fn automations_height(count: usize, chat_size: Size<f32>, m: Metrics) -> f32 {
    m.header + GAP + count as f32 * (m.band + chat_size.height + GAP)
}

/// Rettangolo di una colonna con `count` chat (almeno una riga): intestazione e chat,
/// per portarla in vista (doppio click sull'intestazione).
pub fn column_rect(
    kanban_origin: Point<f32>,
    phase: Phase,
    chat_size: Size<f32>,
    count: usize,
    m: Metrics,
) -> (Point<f32>, Size<f32>) {
    (column_origin(kanban_origin, phase, chat_size), size(column_width(chat_size), phases_height(count, chat_size, m)))
}

/// Come `column_rect`, per la colonna delle Automazioni con `count` chat (vuota: alta
/// come una colonna vuota).
pub fn automations_rect(kanban_origin: Point<f32>, chat_size: Size<f32>, count: usize, m: Metrics) -> (Point<f32>, Size<f32>) {
    let height = automations_height(count, chat_size, m).max(phases_height(1, chat_size, m));
    (kanban_origin, size(column_width(chat_size), height))
}

/// Chat nella colonna di fase piu' piena (almeno 1: il kanban vuoto ha posto per una riga).
pub fn rows(chats: &[(NodeId, Phase)]) -> usize {
    let mut per_column = [0usize; COLUMNS];
    for (_, phase) in chats {
        per_column[column_index(*phase)] += 1;
    }
    per_column.iter().copied().max().unwrap_or(0).max(1)
}

/// `automations`: le chat della colonna delle Automazioni, impilate in ordine di id,
/// ognuna sotto la sua fascia. `chats`: le chat delle fasi.
pub fn layout(
    origin: Point<f32>,
    automations: &[NodeId],
    chats: &[(NodeId, Phase)],
    chat_size: Size<f32>,
    m: Metrics,
) -> KanbanLayout {
    let column = column_width(chat_size);
    let mut positions = Vec::with_capacity(automations.len() + chats.len());
    let mut bands = Vec::with_capacity(automations.len());
    let mut scheduled = automations.to_vec();
    scheduled.sort();
    for (row, id) in scheduled.into_iter().enumerate() {
        let band = point(origin.x + GAP, origin.y + m.header + GAP + row as f32 * (m.band + chat_size.height + GAP));
        bands.push((id, band));
        positions.push((id, point(band.x, band.y + m.band)));
    }
    let mut sorted = chats.to_vec();
    sorted.sort_by_key(|(id, _)| *id);
    let mut per_column = [0usize; COLUMNS];
    for (id, phase) in sorted {
        let col = column_index(phase);
        let row = per_column[col];
        per_column[col] += 1;
        let x = origin.x + col as f32 * column + GAP;
        let y = origin.y + m.header + GAP + row as f32 * (chat_size.height + GAP);
        positions.push((id, point(x, y)));
    }
    let height = phases_height(rows(chats), chat_size, m).max(automations_height(automations.len(), chat_size, m));
    KanbanLayout { size: size(COLUMNS as f32 * column, height), positions, bands }
}

pub fn column_at(
    kanban_origin: Point<f32>,
    kanban_size: Size<f32>,
    chat_size: Size<f32>,
    p: Point<f32>,
) -> Option<Column> {
    let (dx, dy) = (p.x - kanban_origin.x, p.y - kanban_origin.y);
    if dx < 0. || dy < 0. || dx >= kanban_size.width || dy >= kanban_size.height {
        return None;
    }
    match ((dx / column_width(chat_size)) as usize).checked_sub(1) {
        None => Some(Column::Automations),
        Some(index) => Phase::ALL.get(index).copied().map(Column::Phase),
    }
}

/// Porta una dimensione di chat al minimo (una dimensione non finita vale il default).
pub fn clamp_chat_size(s: Size<f32>) -> Size<f32> {
    if !s.width.is_finite() || !s.height.is_finite() {
        return DEFAULT_CHAT_SIZE;
    }
    size(s.width.max(MIN_CHAT_SIZE.width), s.height.max(MIN_CHAT_SIZE.height))
}

/// Inverso di `layout`: la dimensione delle chat che da' al kanban la dimensione
/// chiesta (resize dalla maniglia) con `rows` righe (`rows(chats)`) e `automations` chat
/// nella colonna delle Automazioni; al minimo.
pub fn chat_size_for(kanban_size: Size<f32>, rows: usize, automations: usize, m: Metrics) -> Size<f32> {
    let rows = rows.max(1) as f32;
    let available = kanban_size.height - m.header - GAP;
    let mut height = available / rows - GAP;
    if automations > 0 {
        height = height.min(available / automations as f32 - m.band - GAP);
    }
    clamp_chat_size(size(kanban_size.width / COLUMNS as f32 - 2. * GAP, height))
}

/// `chat_size` dal `data` del nodo kanban; mancante o non valido → default, sotto il
/// minimo → al minimo.
pub fn chat_size_from_data(data: &serde_json::Value) -> Size<f32> {
    let pair = data.get("chat_size").and_then(|v| v.as_array()).and_then(|a| match a.as_slice() {
        [w, h] => Some((w.as_f64()?, h.as_f64()?)),
        _ => None,
    });
    match pair {
        Some((w, h)) => clamp_chat_size(size(w as f32, h as f32)),
        None => DEFAULT_CHAT_SIZE,
    }
}

/// Scrive `chat_size` nel `data` del nodo kanban, tenendo le altre chiavi.
pub fn chat_size_to_data(data: &serde_json::Value, chat_size: Size<f32>) -> serde_json::Value {
    let mut map = data.as_object().cloned().unwrap_or_default();
    map.insert("chat_size".into(), serde_json::json!([chat_size.width, chat_size.height]));
    serde_json::Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;
    use serde_json::json;
    use superzed_sessions::Phase;

    const D: Size<f32> = DEFAULT_CHAT_SIZE;
    const M: Metrics = Metrics { header: 64., band: 96. };
    const HEADER: f32 = M.header;

    #[test]
    fn metrics_follow_the_rem() {
        assert_eq!(Metrics::for_rem(16.), M, "a 16 px come prima");
        let big = Metrics::for_rem(24.);
        assert_eq!(big, Metrics { header: 96., band: 144. });
        let chats = [(NodeId(1), Phase::New), (NodeId(2), Phase::New)];
        let l = layout(point(0., 0.), &[], &chats, D, big);
        assert_eq!(l.positions[0].1, point(3. * column_width(D) + GAP, 96. + GAP), "la prima chat sotto l'intestazione piu' alta");
        assert_eq!(l.size.height, 96. + 2. * (D.height + GAP) + GAP);
        assert_eq!(chat_size_for(l.size, 2, 0, big), D, "inverso con le stesse misure");
        assert_eq!(column_rect(point(0., 0.), Phase::New, D, 2, big).1.height, l.size.height);
        let l = layout(point(0., 0.), &[NodeId(3)], &[], D, big);
        assert_eq!(l.bands, vec![(NodeId(3), point(GAP, 96. + GAP))]);
        assert_eq!(l.positions, vec![(NodeId(3), point(GAP, 96. + GAP + 144.))], "la chat sta sotto la fascia piu' alta");
    }

    #[test]
    fn empty_kanban_has_room_for_one_chat_per_column() {
        let l = layout(point(0., 0.), &[], &[], D, M);
        assert!(l.positions.is_empty() && l.bands.is_empty());
        assert_eq!(l.size.width, COLUMNS as f32 * column_width(D));
        assert_eq!(l.size.height, HEADER + D.height + 2. * GAP);
        assert_eq!(D, size(800., 560.));
        assert_eq!(column_width(D), 800. + 2. * GAP);
    }

    #[test]
    fn chats_stack_in_their_phase_column_by_node_id() {
        let origin = point(100., 50.);
        let chats = [
            (NodeId(7), Phase::Plan),
            (NodeId(2), Phase::New),
            (NodeId(5), Phase::New),
            (NodeId(9), Phase::Done),
        ];
        let l = layout(origin, &[], &chats, D, M);
        let pos = |id: u64| l.positions.iter().find(|(n, _)| n.0 == id).unwrap().1;
        let cw = column_width(D);
        let new_x = 100. + 3. * cw + GAP;
        assert_eq!(pos(2), point(new_x, 50. + HEADER + GAP));
        assert_eq!(pos(5), point(new_x, 50. + HEADER + GAP + D.height + GAP), "sotto la 2");
        assert_eq!(pos(7), point(100. + 6. * cw + GAP, 50. + HEADER + GAP), "colonna Piano");
        assert_eq!(pos(9).x, 100. + 8. * cw + GAP);
        assert_eq!(l.size.height, HEADER + 2. * (D.height + GAP) + GAP, "la colonna piu' piena");
    }

    #[test]
    fn automations_stack_in_the_first_column_under_their_band_by_node_id() {
        let origin = point(100., 50.);
        let l = layout(origin, &[NodeId(9), NodeId(3)], &[(NodeId(4), Phase::Others)], D, M);
        let step = M.band + D.height + GAP;
        assert_eq!(l.bands, vec![(NodeId(3), point(116., 50. + HEADER + GAP)), (NodeId(9), point(116., 50. + HEADER + GAP + step))]);
        let pos = |id: u64| l.positions.iter().find(|(n, _)| n.0 == id).unwrap().1;
        assert_eq!(pos(3), point(116., 50. + HEADER + GAP + M.band));
        assert_eq!(pos(9), point(116., 50. + HEADER + GAP + step + M.band));
        assert_eq!(pos(4), point(100. + column_width(D) + GAP, 50. + HEADER + GAP), "Others e' la seconda colonna");
        assert_eq!(l.size.height, HEADER + GAP + 2. * step, "la colonna delle Automazioni e' la piu' alta");
        assert_eq!(automations_rect(origin, D, 2, M), (origin, size(column_width(D), l.size.height)));
        assert_eq!(automations_rect(origin, D, 0, M).1.height, HEADER + D.height + 2. * GAP, "vuota: una riga");
    }

    #[test]
    fn layout_uses_the_given_chat_size() {
        let s = size(500., 300.);
        let chats = [(NodeId(1), Phase::New), (NodeId(2), Phase::New), (NodeId(3), Phase::Spec)];
        let l = layout(point(0., 0.), &[], &chats, s, M);
        let pos = |id: u64| l.positions.iter().find(|(n, _)| n.0 == id).unwrap().1;
        let cw = 500. + 2. * GAP;
        assert_eq!(pos(2), point(3. * cw + GAP, HEADER + GAP + 300. + GAP));
        assert_eq!(pos(3), point(5. * cw + GAP, HEADER + GAP));
        assert_eq!(l.size, size(COLUMNS as f32 * (500. + 2. * GAP), HEADER + 2. * (300. + GAP) + GAP));
        assert_eq!(column_origin(point(0., 0.), Phase::Spec, s), point(5. * cw, 0.));
    }

    #[test]
    fn column_at_finds_columns_and_rejects_outside() {
        let (o, s) = (point(0., 0.), layout(point(0., 0.), &[], &[], D, M).size);
        let cw = column_width(D);
        assert_eq!(column_at(o, s, D, point(10., 10.)), Some(Column::Automations));
        assert_eq!(column_at(o, s, D, point(cw + 1., 10.)), Some(Column::Phase(Phase::Others)));
        assert_eq!(column_at(o, s, D, point(cw * 2. + 1., 10.)), Some(Column::Phase(Phase::Analysis)));
        assert_eq!(column_at(o, s, D, point(cw * 3. + 1., 200.)), Some(Column::Phase(Phase::New)));
        assert_eq!(column_at(o, s, D, point(cw * 5. + 1., 200.)), Some(Column::Phase(Phase::Spec)));
        assert_eq!(column_at(o, s, D, point(s.width - 1., s.height - 1.)), Some(Column::Phase(Phase::Done)));
        assert_eq!(column_at(o, s, D, point(-1., 10.)), None);
        assert_eq!(column_at(o, s, D, point(10., s.height + 1.)), None);
        assert_eq!(column_at(o, s, D, point(s.width + 1., 10.)), None);
        assert_eq!(column_origin(point(10., 20.), Phase::Plan, D), point(10. + 6. * cw, 20.));
        // con chat piu' piccole le colonne sono piu' strette
        let small = MIN_CHAT_SIZE;
        let ss = layout(o, &[], &[], small, M).size;
        assert_eq!(column_at(o, ss, small, point(4. * column_width(small) + 1., 100.)), Some(Column::Phase(Phase::Brainstorming)));
    }

    #[test]
    fn column_rect_covers_header_and_chats() {
        let s = size(500., 300.);
        let (o, r) = column_rect(point(10., 20.), Phase::Spec, s, 2, M);
        assert_eq!(o, point(10. + 5. * column_width(s), 20.));
        assert_eq!(r, size(column_width(s), HEADER + 2. * (300. + GAP) + GAP));
        assert_eq!(column_rect(point(0., 0.), Phase::New, s, 0, M).1.height, HEADER + 300. + 2. * GAP, "vuota: una riga");
    }

    #[test]
    fn chat_size_for_inverts_the_layout_and_clamps() {
        let chats = [(NodeId(1), Phase::New), (NodeId(2), Phase::New), (NodeId(3), Phase::Plan)];
        let want = size(900., 600.);
        let k = layout(point(0., 0.), &[], &chats, want, M).size;
        assert_eq!(rows(&chats), 2);
        assert_eq!(chat_size_for(k, rows(&chats), 0, M), want, "due righe: l'altezza si divide");
        let k1 = layout(point(0., 0.), &[], &[], want, M).size;
        assert_eq!(rows(&[]), 1, "kanban vuoto: una riga");
        assert_eq!(chat_size_for(k1, rows(&[]), 0, M), want);
        assert_eq!(chat_size_for(k1, 0, 0, M), want, "zero righe vale una");
        assert_eq!(chat_size_for(size(10., 10.), 2, 0, M), MIN_CHAT_SIZE, "al minimo");
        assert_eq!(chat_size_for(size(COLUMNS as f32 * 1000., 10.), 1, 0, M), size(1000. - 2. * GAP, MIN_CHAT_SIZE.height));
        // la colonna delle Automazioni piu' alta delle fasi, e il contrario
        let scheduled = [NodeId(4), NodeId(5), NodeId(6)];
        let tall = layout(point(0., 0.), &scheduled, &chats, want, M).size;
        assert_eq!(chat_size_for(tall, rows(&chats), 3, M), want);
        let short = layout(point(0., 0.), &scheduled[..1], &chats, want, M).size;
        assert_eq!(chat_size_for(short, rows(&chats), 1, M), want);
    }

    #[test]
    fn chat_size_from_and_to_data() {
        assert_eq!(chat_size_from_data(&serde_json::Value::Null), D);
        assert_eq!(chat_size_from_data(&json!({})), D);
        assert_eq!(chat_size_from_data(&json!({"chat_size": "big"})), D);
        assert_eq!(chat_size_from_data(&json!({"chat_size": [1.0]})), D);
        assert_eq!(chat_size_from_data(&json!({"chat_size": [1.0, "x"]})), D);
        assert_eq!(chat_size_from_data(&json!({"chat_size": [1000.0, 700.0]})), size(1000., 700.));
        assert_eq!(chat_size_from_data(&json!({"chat_size": [10, 700]})), size(MIN_CHAT_SIZE.width, 700.));
        let data = chat_size_to_data(&json!({"other": 1}), size(900., 600.));
        assert_eq!(data, json!({"other": 1, "chat_size": [900.0, 600.0]}));
        assert_eq!(chat_size_to_data(&serde_json::Value::Null, D), json!({"chat_size": [800.0, 560.0]}));
        assert_eq!(chat_size_from_data(&data), size(900., 600.));
    }
}
