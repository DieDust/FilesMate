// Modified by the FilesMate contributors.

use std::borrow::Cow;

use etagere::BucketedAtlasAllocator;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_WRITE, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_WRITE,
    D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8_UNORM, DXGI_SAMPLE_DESC,
};

use super::{AtlasTextureList, DirectXAtlasTexture, page_shadow};
use crate::{AtlasTextureId, AtlasTextureKind, AtlasTile};

const STAGING_EDGE: i32 = 256;
const MAX_PENDING_TILES: usize = 512;

pub(super) struct StagedAtlasUploads {
    monochrome: UploadBatch,
    polychrome: UploadBatch,
}

struct UploadBatch {
    format: DXGI_FORMAT,
    bytes_per_pixel: usize,
    layout: BucketedAtlasAllocator,
    pending: Vec<PendingTile>,
    // Two bounded write-only sources per format. A nonblocking Map decides
    // when a source can be reused after the previous frame's copies.
    sources: [Option<ID3D11Texture2D>; 2],
}

struct PendingTile {
    destination: AtlasTile,
    source: D3D11_BOX,
    pixels: Vec<u8>,
}

impl StagedAtlasUploads {
    pub(super) fn new() -> Self {
        Self {
            monochrome: UploadBatch::new(DXGI_FORMAT_R8_UNORM, 1),
            polychrome: UploadBatch::new(DXGI_FORMAT_B8G8R8A8_UNORM, 4),
        }
    }

    fn batch(&mut self, kind: AtlasTextureKind) -> &mut UploadBatch {
        match kind {
            AtlasTextureKind::Monochrome => &mut self.monochrome,
            AtlasTextureKind::Polychrome => &mut self.polychrome,
        }
    }

    pub(super) fn queue(&mut self, tile: &AtlasTile, pixels: &mut Cow<'_, [u8]>) -> bool {
        let batch = self.batch(tile.texture_id.kind);
        let size = tile.bounds.size;
        if batch.pending.len() >= MAX_PENDING_TILES
            || page_shadow::image_len(size.width.0 as usize, size.height.0 as usize, batch.bytes_per_pixel)
                != Some(pixels.len())
        {
            return false;
        }
        let Some(allocation) = batch.layout.allocate(size.into()) else {
            return false;
        };
        let origin = allocation.rectangle.min;
        batch.pending.push(PendingTile {
            destination: tile.clone(),
            source: D3D11_BOX {
                left: origin.x as u32,
                top: origin.y as u32,
                front: 0,
                right: (origin.x + size.width.0) as u32,
                bottom: (origin.y + size.height.0) as u32,
                back: 1,
            },
            pixels: std::mem::take(pixels).into_owned(),
        });
        true
    }

    pub(super) fn discard_texture(&mut self, id: AtlasTextureId) {
        let batch = self.batch(id.kind);
        batch.pending.retain(|tile| tile.destination.texture_id != id);
        if batch.pending.is_empty() {
            batch.layout.clear();
        }
    }

    pub(super) fn commit(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        monochrome: &AtlasTextureList<DirectXAtlasTexture>,
        polychrome: &AtlasTextureList<DirectXAtlasTexture>,
    ) {
        self.monochrome.commit(device, context, monochrome);
        self.polychrome.commit(device, context, polychrome);
    }
}

impl UploadBatch {
    fn new(format: DXGI_FORMAT, bytes_per_pixel: usize) -> Self {
        Self {
            format,
            bytes_per_pixel,
            layout: BucketedAtlasAllocator::new(etagere::size2(STAGING_EDGE, STAGING_EDGE)),
            pending: Vec::new(),
            sources: [None, None],
        }
    }

    fn commit(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        textures: &AtlasTextureList<DirectXAtlasTexture>,
    ) {
        if self.pending.is_empty() {
            return;
        }
        let _span = crate::ui_interval_probe::Span::new("atlas_staging_commit", 0, self.pending.len() as u32);
        let source = self.fill_source(device, context);
        for tile in self.pending.drain(..) {
            let Some(Some(texture)) = textures.textures.get(tile.destination.texture_id.index as usize) else {
                continue;
            };
            let bounds = tile.destination.bounds;
            if let Some(source) = source {
                // Copies on the immediate context precede the sprite draws.
                // Destination boxes cover only newly allocated atlas tiles.
                unsafe {
                    context.CopySubresourceRegion(
                        &texture.texture,
                        0,
                        bounds.left().0 as u32,
                        bounds.top().0 as u32,
                        0,
                        self.sources[source].as_ref().unwrap(),
                        0,
                        Some(&tile.source),
                    );
                }
            } else {
                texture.upload(context, bounds, &tile.pixels);
            }
        }
        self.layout.clear();
    }

    fn fill_source(&mut self, device: &ID3D11Device, context: &ID3D11DeviceContext) -> Option<usize> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: STAGING_EDGE as u32,
            Height: STAGING_EDGE as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: self.format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            ..Default::default()
        };
        for (index, source) in self.sources.iter_mut().enumerate() {
            if source.is_none() {
                unsafe { device.CreateTexture2D(&desc, None, Some(source)) }.ok()?;
            }
            let source = source.as_ref()?;
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            let mapped_result = unsafe {
                context.Map(source, 0, D3D11_MAP_WRITE, D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32, Some(&mut mapped))
            };
            if mapped_result.is_err() {
                continue;
            }
            let pitch = mapped.RowPitch as usize;
            let base = mapped.pData.cast::<u8>();
            if pitch < STAGING_EDGE as usize * self.bytes_per_pixel || base.is_null() {
                unsafe { context.Unmap(source, 0) };
                continue;
            }
            for tile in &self.pending {
                let source = tile.source;
                let row_bytes = (source.right - source.left) as usize * self.bytes_per_pixel;
                let offset = source.top as usize * pitch + source.left as usize * self.bytes_per_pixel;
                for (row, pixels) in tile.pixels.chunks_exact(row_bytes).enumerate() {
                    // The allocator bounds every tile within this mapped texture.
                    unsafe {
                        std::ptr::copy_nonoverlapping(pixels.as_ptr(), base.add(offset + row * pitch), row_bytes);
                    }
                }
            }
            unsafe { context.Unmap(source, 0) };
            return Some(index);
        }
        None
    }
}
