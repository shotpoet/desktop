//! 素材视图的分区。每列自上而下排放若干分区，列宽、分区高度与收起状态保存在本机

use super::*;

pub(super) const HEADER: f32 = 44.;
const MIN_COLUMN: f32 = 200.;
const MIN_ZONE: f32 = 140.;
/// 靠近列的左右边缘多少以内算作另起一列
const EDGE: f32 = 28.;

#[derive(Clone)]
pub(super) struct Zone {
    pub kind: usize,
    pub folded: bool,
    share: f32,
}

#[derive(Clone)]
struct Column {
    share: f32,
    zones: Vec<Zone>,
}

#[derive(Clone)]
pub(super) struct Zones {
    columns: Vec<Column>,
    /// 预览区占可用宽度的比例
    pub preview: f32,
}

#[derive(Clone)]
pub(super) struct Slot {
    pub column: usize,
    pub row: usize,
    pub zone: Zone,
    pub rect: Rect,
    pub open: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Drop {
    Column(usize),
    Zone(usize, usize),
}

fn file() -> std::path::PathBuf {
    shotpoet_core::paths::data_dir().join("canvas-board.json")
}

fn share(value: &Value) -> f32 {
    value.as_f64().map(|v| v as f32).filter(|v| v.is_finite() && *v > 0.).unwrap_or(1.)
}

/// 先保证每一份的最小长度，余下的长度按比例分配
fn split(length: f32, least: f32, shares: &[f32]) -> Vec<f32> {
    let count = shares.len() as f32;
    let spare = length - least * count;
    if spare <= 0. {
        return vec![length / count; shares.len()];
    }
    let total: f32 = shares.iter().sum();
    shares.iter().map(|share| least + spare * share / total).collect()
}

impl Default for Zones {
    fn default() -> Self {
        let zone = |kind| Zone { kind, folded: false, share: 1. };
        Self {
            columns: vec![
                Column { share: 0.5, zones: vec![zone(4)] },
                Column { share: 1., zones: vec![zone(1)] },
                Column { share: 1., zones: vec![zone(2), zone(3)] },
            ],
            preview: 0.45,
        }
    }
}

impl Zones {
    pub fn load() -> Self {
        let saved: Value = std::fs::read(file()).ok().and_then(|v| serde_json::from_slice(&v).ok()).unwrap_or_default();
        let mut seen = HashSet::new();
        let mut columns = Vec::new();
        for column in array(&saved["columns"]) {
            let zones: Vec<_> = array(&column["zones"])
                .iter()
                .filter_map(|zone| {
                    let kind = zone["kind"].as_u64().filter(|kind| (1..=4).contains(kind))? as usize;
                    seen.insert(kind).then(|| Zone { kind, folded: zone["folded"] == true, share: share(&zone["share"]) })
                })
                .collect();
            if !zones.is_empty() {
                columns.push(Column { share: share(&column["share"]), zones });
            }
        }
        if seen.len() != 4 {
            return Self::default();
        }
        Self { columns, preview: share(&saved["preview"]).min(0.9) }
    }

    pub fn save(&self) {
        let columns: Vec<_> = self
            .columns
            .iter()
            .map(|column| {
                let zones: Vec<_> =
                    column.zones.iter().map(|zone| json!({"kind":zone.kind,"folded":zone.folded,"share":zone.share})).collect();
                json!({"share":column.share,"zones":zones})
            })
            .collect();
        let file = file();
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(file, json!({"columns":columns,"preview":self.preview}).to_string());
    }

    pub fn width(&self, available: f32) -> f32 {
        available.max(self.columns.len() as f32 * MIN_COLUMN)
    }

    /// 没有素材的分区只留标题栏，整列都没有素材时照常展开
    pub fn places(&self, width: f32, height: f32, counts: &[usize; 5]) -> Vec<Slot> {
        let shares: Vec<_> = self.columns.iter().map(|column| column.share).collect();
        let mut places = Vec::new();
        let mut x = 0.;
        for (index, (column, w)) in self.columns.iter().zip(split(width, MIN_COLUMN, &shares)).enumerate() {
            let bare = column.zones.iter().all(|zone| counts[zone.kind] == 0);
            let open = |zone: &Zone| !zone.folded && (bare || counts[zone.kind] > 0);
            let shares: Vec<_> = column.zones.iter().filter(|zone| open(zone)).map(|zone| zone.share).collect();
            let closed = (column.zones.len() - shares.len()) as f32 * HEADER;
            let mut heights = split((height - closed).max(0.), MIN_ZONE, &shares).into_iter();
            let mut y = 0.;
            for (row, zone) in column.zones.iter().enumerate() {
                let open = open(zone);
                let h = if open { heights.next().unwrap_or(HEADER) } else { HEADER };
                places.push(Slot { column: index, row, zone: zone.clone(), rect: Rect { x, y, w, h }, open });
                y += h;
            }
            x += w;
        }
        places
    }

    pub fn fold(&mut self, kind: usize) {
        if let Some(zone) = self.columns.iter_mut().flat_map(|column| &mut column.zones).find(|zone| zone.kind == kind) {
            zone.folded = !zone.folded;
        }
    }

    /// 移动 `index` 与右侧一列之间的分隔线
    pub fn resize_column(&mut self, index: usize, places: &[Slot], delta: f32) {
        let mut widths: Vec<_> = places.iter().filter(|place| place.row == 0).map(|place| place.rect.w).collect();
        let Some(pair) = widths.get(index..index + 2).map(|pair| pair[0] + pair[1]) else { return };
        if pair <= MIN_COLUMN * 2. {
            return;
        }
        widths[index] = (widths[index] + delta).clamp(MIN_COLUMN, pair - MIN_COLUMN);
        widths[index + 1] = pair - widths[index];
        for (column, width) in self.columns.iter_mut().zip(widths) {
            column.share = (width - MIN_COLUMN).max(0.01);
        }
    }

    /// 移动 `row` 与下方第一个展开分区之间的分隔线
    pub fn resize_zone(&mut self, column: usize, row: usize, places: &[Slot], delta: f32) {
        let mut heights: Vec<_> =
            places.iter().filter(|place| place.column == column && place.open).map(|place| (place.row, place.rect.h)).collect();
        let Some(index) = heights.iter().position(|(r, _)| *r == row).filter(|index| index + 1 < heights.len()) else { return };
        let pair = heights[index].1 + heights[index + 1].1;
        if pair <= MIN_ZONE * 2. {
            return;
        }
        heights[index].1 = (heights[index].1 + delta).clamp(MIN_ZONE, pair - MIN_ZONE);
        heights[index + 1].1 = pair - heights[index].1;
        for (row, height) in heights {
            self.columns[column].zones[row].share = (height - MIN_ZONE).max(0.01);
        }
    }

    pub fn drop_at(places: &[Slot], (x, y): XY) -> Option<Drop> {
        let last = places.iter().map(|place| place.column).max()?;
        let column = places.iter().filter(|place| x >= place.rect.x).map(|place| place.column).max().unwrap_or(0);
        let rect = places.iter().find(|place| place.column == column)?.rect;
        if x < rect.x + EDGE {
            return Some(Drop::Column(column));
        }
        if x > rect.x + rect.w - EDGE || column == last && x > rect.x + rect.w {
            return Some(Drop::Column(column + 1));
        }
        let row = places.iter().filter(|place| place.column == column && place.rect.y + place.rect.h / 2. < y).count();
        Some(Drop::Zone(column, row))
    }

    /// 落点的提示线
    pub fn drop_line(places: &[Slot], drop: Drop, height: f32) -> Option<Rect> {
        match drop {
            Drop::Column(index) => {
                let end = places.iter().map(|place| place.rect.x + place.rect.w).fold(0., f32::max);
                let x = places.iter().find(|place| place.column == index).map_or(end, |place| place.rect.x);
                Some(Rect { x: (x - 1.5).clamp(0., end - 3.), y: 0., w: 3., h: height })
            }
            Drop::Zone(column, row) => {
                let members: Vec<_> = places.iter().filter(|place| place.column == column).collect();
                let last = members.last()?.rect;
                let y = members.get(row).map_or(last.y + last.h, |place| place.rect.y);
                Some(Rect { x: last.x, y: (y - 1.5).clamp(0., height - 3.), w: last.w, h: 3. })
            }
        }
    }

    pub fn relocate(&mut self, kind: usize, drop: Drop) {
        let Some((from, row)) = self
            .columns
            .iter()
            .enumerate()
            .find_map(|(index, column)| Some((index, column.zones.iter().position(|zone| zone.kind == kind)?)))
        else {
            return;
        };
        // 原位置先留空位，插入后再清除，落点的序号不受影响
        let vacant = Zone { kind: 0, folded: false, share: 1. };
        let zone = std::mem::replace(&mut self.columns[from].zones[row], vacant);
        match drop {
            Drop::Column(index) => {
                let share = self.columns.iter().map(|column| column.share).sum::<f32>() / self.columns.len() as f32;
                self.columns.insert(index.min(self.columns.len()), Column { share, zones: vec![Zone { share: 1., ..zone }] });
            }
            Drop::Zone(column, row) => {
                let Some(column) = self.columns.get_mut(column) else { return };
                let open = column.zones.iter().filter(|zone| zone.kind != 0).map(|zone| zone.share).collect::<Vec<_>>();
                let share = if open.is_empty() { 1. } else { open.iter().sum::<f32>() / open.len() as f32 };
                column.zones.insert(row.min(column.zones.len()), Zone { share, ..zone });
            }
        }
        for column in &mut self.columns {
            column.zones.retain(|zone| zone.kind != 0);
        }
        self.columns.retain(|column| !column.zones.is_empty());
    }
}
