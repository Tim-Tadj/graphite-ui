use super::*;
use crate::plan::DrawItem;
use crate::render::elapsed_ms;
use crate::texture::{Levels, Texture};
use graphite_ui_view::{CpuReason, GpuContext, GpuFault};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, MutexGuard};
use std::time::Instant;

/// Data on the GPU, keyed by the address of its data. The weak handle
/// keeps that address from being reused while the entry exists, and tells
/// when the application has let the data go.
pub(super) struct Upload {
    pub(super) alive: Box<dyn Fn() -> bool + Send>,
    /// The data it holds now, which a dynamic layer's slot replaces.
    pub(super) source: usize,
    pub(super) buffers: Vec<wgpu::Buffer>,
    pub(super) texture: Option<wgpu::Texture>,
    pub(super) bytes: usize,
    /// The frame that last drew it.
    pub(super) used: u64,
}

#[derive(Default)]
pub(super) struct Uploads {
    pub(super) entries: HashMap<usize, Upload>,
    pub(super) frame: u64,
}

impl Uploads {
    /// Whether an upload is still wanted: its data is held, or it is a
    /// dynamic layer's slot drawn lately, whose data is replaced often.
    pub(super) fn kept(&self, key: usize, upload: &Upload) -> bool {
        (upload.alive)() || (key & 1 == 1 && self.frame - upload.used < SLOT_FRAMES)
    }

    pub(super) fn retain(&mut self) {
        let gone: Vec<usize> = (self.entries.iter())
            .filter(|(key, upload)| !self.kept(**key, upload))
            .map(|(key, _)| *key)
            .collect();
        gone.iter().for_each(|key| drop(self.entries.remove(key)));
    }

    pub(super) fn bytes(&self) -> usize {
        self.entries.values().map(|upload| upload.bytes).sum()
    }

    /// Drops what the application has let go, then the least recently
    /// drawn until `limit` bytes are held; this frame's stay.
    pub(super) fn trim(&mut self, limit: usize) {
        self.retain();
        let mut held = self.bytes();
        if held <= limit {
            return;
        }
        let mut order: Vec<(u64, usize)> = self
            .entries
            .iter()
            .map(|(key, upload)| (upload.used, *key))
            .collect();
        order.sort_unstable();
        for (used, key) in order {
            if held <= limit || used == self.frame {
                break;
            }
            held -= self.entries.remove(&key).map_or(0, |upload| upload.bytes);
        }
    }
}

/// One frame's access to the upload cache, with its upload budget.
pub(super) struct Uploader<'a> {
    pub(super) gpu: &'a GpuContext,
    pub(super) cache: MutexGuard<'a, Uploads>,
    pub(super) budget: usize,
    pub(super) spent: usize,
    pub(super) ms: f32,
    /// A dynamic item's layer and chunk, and how many uploads it has
    /// asked for, which key the slots its data is rewritten into.
    pub(super) slot: Option<(u64, usize, usize)>,
}

impl<'a> Uploader<'a> {
    pub(super) fn new(gpu: &'a GpuContext, kit: &'a Kit, budget: usize) -> Self {
        let mut cache = lock(&kit.uploads);
        cache.frame += 1;
        cache.retain();
        Self {
            gpu,
            cache,
            budget,
            spent: 0,
            ms: 0.,
            slot: None,
        }
    }

    /// Keys the uploads of `item` that follow by its slot when it is
    /// dynamic.
    pub(super) fn begin(&mut self, item: &DrawItem) {
        self.slot = item.dynamic.then_some((item.id.0, item.chunk, 0));
    }

    /// Puts `data` on the GPU unless it is there, `items` per buffer of
    /// `width` bytes each; `bytes` is only made for an upload. The first
    /// upload of a frame always goes, so every item arrives in time.
    pub(super) fn get<'d, T: Send + Sync + 'static>(
        &mut self,
        data: &Arc<[T]>,
        width: usize,
        items: usize,
        bytes: impl FnOnce() -> Cow<'d, [u8]>,
    ) -> Result<Vec<wgpu::Buffer>, Skip> {
        let source = Arc::as_ptr(data).cast::<u8>() as usize;
        // Slot keys are odd, as data behind an `Arc` is aligned.
        let key = match &mut self.slot {
            Some((layer, chunk, calls)) => {
                *calls += 1;
                let mut hasher = std::hash::DefaultHasher::new();
                std::hash::Hash::hash(&(*layer, *chunk, *calls), &mut hasher);
                std::hash::Hasher::finish(&hasher) as usize | 1
            }
            None => source,
        };
        let frame = self.cache.frame;
        let size = data.len() * width;
        let parts = size.div_ceil((items.max(1) * width).max(1));
        let cached = self.cache.entries.get_mut(&key);
        if let Some(upload) = cached {
            if upload.source == source && (upload.alive)() {
                upload.used = frame;
                return Ok(upload.buffers.clone());
            }
            // A dynamic layer's new data of the same size is written over
            // its old buffers, so replacing it allocates nothing.
            if key != source && upload.bytes == size && upload.buffers.len() == parts {
                if self.spent > 0 && self.spent.saturating_add(size) > self.budget {
                    return Err(Skip::Wait);
                }
                let started = Instant::now();
                let bytes = bytes();
                for (buffer, part) in upload
                    .buffers
                    .iter()
                    .zip(bytes.chunks(items.max(1) * width))
                {
                    self.gpu.queue.write_buffer(buffer, 0, part);
                }
                let owner = Arc::downgrade(data);
                upload.alive = Box::new(move || owner.strong_count() > 0);
                (upload.source, upload.used) = (source, frame);
                self.spent += size;
                self.ms += elapsed_ms(started);
                return Ok(upload.buffers.clone());
            }
        }
        if self.spent > 0 && self.spent.saturating_add(size) > self.budget {
            return Err(Skip::Wait);
        }
        let started = Instant::now();
        let (gpu, bytes) = (self.gpu, bytes());
        let parts = || bytes.chunks(items.max(1) * width);
        let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let buffers: Vec<wgpu::Buffer> = parts()
            .map(|part| {
                gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("scene data"),
                    size: part.len() as u64,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .collect();
        if let Some(error) = pollster::block_on(scope.pop()) {
            let reason = gpu.fail(GpuFault::Error(error));
            return Err(Skip::Fail(reason.unwrap_or(CpuReason::OutOfMemory)));
        }
        for (buffer, part) in buffers.iter().zip(parts()) {
            gpu.queue.write_buffer(buffer, 0, part);
        }
        let owner = Arc::downgrade(data);
        self.cache.entries.insert(
            key,
            Upload {
                alive: Box::new(move || owner.strong_count() > 0),
                source,
                buffers: buffers.clone(),
                texture: None,
                bytes: size,
                used: frame,
            },
        );
        self.spent += size;
        self.ms += elapsed_ms(started);
        Ok(buffers)
    }

    /// Puts a texture and its smaller levels on the GPU unless they are
    /// there, as bytes for colour and floats for one channel, read texel
    /// by texel so that filtering matches the CPU's.
    pub(super) fn texture(
        &mut self,
        kit: &Kit,
        texture: &Arc<Texture>,
    ) -> Result<wgpu::Texture, Skip> {
        let key = Arc::as_ptr(texture).cast::<u8>() as usize;
        let frame = self.cache.frame;
        let cached = self.cache.entries.get_mut(&key);
        if let Some(upload) = cached.filter(|upload| (upload.alive)()) {
            upload.used = frame;
            return upload.texture.clone().ok_or(Skip::TooLarge);
        }
        if texture.width().max(texture.height()) > kit.max_side {
            return Err(Skip::TooLarge);
        }
        let size = texture.bytes();
        if self.spent > 0 && self.spent.saturating_add(size) > self.budget {
            return Err(Skip::Wait);
        }
        let started = Instant::now();
        let pyramid = texture.pyramid();
        let format = match pyramid.levels {
            Levels::Rgba(_) => TEXELS,
            Levels::Float(_) => VALUES,
        };
        let gpu = self.gpu;
        let made = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("surface texture"),
            size: wgpu::Extent3d {
                width: texture.width(),
                height: texture.height(),
                depth_or_array_layers: 1,
            },
            mip_level_count: pyramid.sizes.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (level, &[width, height]) in pyramid.sizes.iter().enumerate() {
            let bytes: &[u8] = match &pyramid.levels {
                Levels::Rgba(levels) => bytemuck::cast_slice(&levels[level]),
                Levels::Float(levels) => bytemuck::cast_slice(&levels[level]),
            };
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &made,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
        let owner = Arc::downgrade(texture);
        self.cache.entries.insert(
            key,
            Upload {
                alive: Box::new(move || owner.strong_count() > 0),
                source: key,
                buffers: Vec::new(),
                texture: Some(made.clone()),
                bytes: size,
                used: frame,
            },
        );
        self.spent += size;
        self.ms += elapsed_ms(started);
        Ok(made)
    }

    /// Trims the cache to `limit` bytes and returns the time spent
    /// uploading and the bytes held.
    pub(super) fn finish(mut self, limit: usize) -> (f32, usize) {
        self.cache.trim(limit);
        (self.ms, self.cache.bytes())
    }
}
