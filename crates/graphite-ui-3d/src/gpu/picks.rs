use super::*;
use crate::render::{Hit, Picks, Span, nearest};
use graphite_ui_view::{GpuContext, GpuFault};
use std::sync::{Arc, Mutex};

pub(super) struct Tile {
    pub(super) origin: [i32; 2],
    pub(super) size: [i32; 2],
    pub(super) cells: Vec<[u32; 2]>,
}

impl Tile {
    pub(super) fn read(bytes: &[u8], (origin, size): ([i32; 2], [i32; 2]), row: u32) -> Self {
        let cells = (0..size[1] as usize)
            .flat_map(|line| {
                (0..size[0] as usize)
                    .map(move |column| line * row as usize + column * PICK_BYTES as usize)
            })
            .map(|at| [word(bytes, at), word(bytes, at + 4)])
            .collect();
        Self {
            origin,
            size,
            cells,
        }
    }
    pub(super) fn covers(&self, [left, top, right, bottom]: [i32; 4]) -> bool {
        let [x, y] = self.origin;
        left >= x && top >= y && right < x + self.size[0] && bottom < y + self.size[1]
    }
    pub(super) fn cell(&self, column: i32, row: i32) -> Option<(f32, u32)> {
        let at = (column - self.origin[0]) + (row - self.origin[1]) * self.size[0];
        let [id, depth] = self.cells[at as usize];
        (id != EMPTY).then_some((f32::from_bits(depth), id))
    }
}

/// A frame's id target, with the tile around the pointer that came back
/// with the frame; the rest is copied back only when a pick needs it.
pub(super) struct GpuPicks {
    pub(super) gpu: Arc<GpuContext>,
    pub(super) kit: Arc<Kit>,
    pub(super) texture: Option<wgpu::Texture>,
    pub(super) size: [i32; 2],
    pub(super) tile_side: i32,
    pub(super) spans: Vec<Span>,
    pub(super) tile: Mutex<Option<Tile>>,
}

impl GpuPicks {
    pub(super) fn read(&self, x: i32, y: i32, radius: i32) -> Option<Tile> {
        self.read_area(region(
            [x, y],
            self.tile_side.max(2 * radius + 1),
            self.size,
        ))
    }
    /// Copies back the ids of `area`, origin and size, alone.
    pub(super) fn read_area(&self, area: ([i32; 2], [i32; 2])) -> Option<Tile> {
        let (texture, gpu) = (self.texture.as_ref()?, &self.gpu);
        if gpu.failure().is_some() || area.1[0] <= 0 || area.1[1] <= 0 {
            return None;
        }
        let row = padded_row(area.1[0] as u32 * PICK_BYTES);
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pick tile"),
            size: u64::from(row) * area.1[1] as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        copy_ids(&mut encoder, texture, area, &buffer, 0, row);
        let submission = gpu.queue.submit([encoder.finish()]);
        let mapped = gpu.request_map(&buffer, None);
        match gpu.await_map(submission, &mapped, PICK_WAIT) {
            Ok(_) => {}
            // A busy GPU costs this pick only; the next frame brings a tile.
            Err(GpuFault::Wait(wgpu::PollError::Timeout)) => return None,
            Err(fault) => {
                gpu.fail(fault);
                return None;
            }
        }
        let bytes = buffer.slice(..).get_mapped_range().ok()?;
        Some(Tile::read(&bytes, area, row))
    }
}

impl Picks for GpuPicks {
    fn pick(&self, x: i32, y: i32, radius: i32) -> Option<Hit> {
        let [width, height] = self.size;
        let wanted = [
            (x - radius).max(0),
            (y - radius).max(0),
            (x + radius).min(width - 1),
            (y + radius).min(height - 1),
        ];
        if wanted[0] > wanted[2] || wanted[1] > wanted[3] {
            return None;
        }
        let mut tile = lock(&self.tile);
        if !tile.as_ref().is_some_and(|tile| tile.covers(wanted)) {
            *tile = self.read(x, y, radius);
        }
        let tile = tile.as_ref()?;
        nearest(x, y, radius, self.size, &self.spans, |column, row| {
            tile.cell(column, row)
        })
    }
    fn ids(&self, [x, y]: [i32; 2], [width, height]: [i32; 2]) -> Option<Vec<u32>> {
        let [columns, rows] = self.size;
        let low = [x.clamp(0, columns), y.clamp(0, rows)];
        let high = [(x + width).clamp(0, columns), (y + height).clamp(0, rows)];
        let size = [high[0] - low[0], high[1] - low[1]];
        let tile = if size[0] > 0 && size[1] > 0 {
            Some(self.read_area((low, size))?)
        } else {
            None
        };
        let cell = |column: i32, row: i32| {
            let inside = (low[0]..high[0]).contains(&column) && (low[1]..high[1]).contains(&row);
            let found = inside.then(|| tile.as_ref()?.cell(column, row)).flatten();
            found.map_or(EMPTY, |(_, id)| id)
        };
        Some(
            (y..y + height)
                .flat_map(|row| (x..x + width).map(move |column| cell(column, row)))
                .collect(),
        )
    }
}

impl Drop for GpuPicks {
    fn drop(&mut self) {
        if let Some(texture) = self.texture.take() {
            self.kit.keep_picks(texture);
        }
    }
}
