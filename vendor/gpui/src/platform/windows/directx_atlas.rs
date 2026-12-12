// Modified by the FilesMate contributors.

#[path = "atlas_page_shadow.rs"]
mod page_shadow;
#[path = "atlas_staging.rs"]
mod staging;
use page_shadow::{ExperimentLease, PageShadow, VersionBudget};
use staging::StagedAtlasUploads;
use collections::FxHashMap;
use windows::core::Interface;
use etagere::BucketedAtlasAllocator;
use parking_lot::Mutex;
use windows::Win32::Graphics::{
    Direct3D11::{
        D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA, D3D11_BOX, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
        ID3D11Device, ID3D11DeviceContext, ID3D11DeviceContext1, ID3D11ShaderResourceView, ID3D11Texture2D, D3D11_COPY_NO_OVERWRITE,
    },
    Dxgi::Common::*,
};

use crate::{
    AtlasKey, AtlasTextureId, AtlasTextureKind, AtlasTile, Bounds, DevicePixels, PlatformAtlas,
    Point, Size, platform::AtlasTextureList,
};

pub(crate) struct DirectXAtlas(Mutex<DirectXAtlasState>);

struct DirectXAtlasState {
    device: ID3D11Device,
    device_context: ID3D11DeviceContext,
    monochrome_textures: AtlasTextureList<DirectXAtlasTexture>,
    polychrome_textures: AtlasTextureList<DirectXAtlasTexture>,
    tiles_by_key: FxHashMap<AtlasKey, AtlasTile>,
    staged_uploads: Option<StagedAtlasUploads>,
    versioned: bool,
    // Bounded phase-one policy: retain old backing resources until device reset
    // or atlas destruction. Never recycle a possibly in-flight version.
    retired: Vec<(ID3D11Texture2D, [Option<ID3D11ShaderResourceView>; 1])>,
    version_budget: VersionBudget,
    experiment_requested: bool,
    // MUST remain last: release admission only after all resource fields drop.
    _experiment_lease: Option<ExperimentLease<'static>>,
}

struct DirectXAtlasTexture {
    id: AtlasTextureId,
    bytes_per_pixel: u32,
    allocator: BucketedAtlasAllocator,
    texture: ID3D11Texture2D,
    view: [Option<ID3D11ShaderResourceView>; 1],
    live_atlas_keys: u32,
    dedicated_large: bool,
    desc: D3D11_TEXTURE2D_DESC,
    shadow: Option<PageShadow>,
}

fn is_large_ephemeral_tile(size: Size<DevicePixels>, kind: AtlasTextureKind) -> bool {
    kind == AtlasTextureKind::Polychrome && (size.width.0 > 512 || size.height.0 > 512)
}

fn no_overwrite_enabled() -> bool {
    static NO_OVERWRITE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *NO_OVERWRITE.get_or_init(|| {
        std::env::var_os("FILESMATE_ATLAS_NO_OVERWRITE").is_some_and(|value| value == "1")
    })
}

impl DirectXAtlas {
    pub(crate) fn new(
        device: &ID3D11Device,
        device_context: &ID3D11DeviceContext,
        software: bool,
    ) -> Self {
        let experiment_requested = std::env::var_os("FILESMATE_ATLAS_VERSIONED_PAGE").is_some_and(|v| v == "1")
            && !std::env::var_os("FILESMATE_ATLAS_NO_OVERWRITE").is_some_and(|v| v == "1");
        let lease = ExperimentLease::acquire(experiment_requested);
        DirectXAtlas(Mutex::new(DirectXAtlasState {
            device: device.clone(),
            device_context: device_context.clone(),
            monochrome_textures: Default::default(),
            polychrome_textures: Default::default(),
            tiles_by_key: Default::default(),
            staged_uploads: staged_uploads(software, experiment_requested),
            versioned: lease.is_some(),
            retired: Vec::new(),
            version_budget: VersionBudget::default(),
            experiment_requested,
            _experiment_lease: lease,
        }))
    }

    pub(crate) fn get_texture_view(
        &self,
        id: AtlasTextureId,
    ) -> [Option<ID3D11ShaderResourceView>; 1] {
        let lock = self.0.lock();
        let tex = lock.texture(id);
        assert!(!tex.shadow.as_ref().is_some_and(PageShadow::dirty),
            "atlas scene sampled before commit_pending");
        tex.view.clone()
    }

    /// Called before ANY batch consumes texture views. CPU paint is not ready
    /// for display until this commit and submission have also completed.
    pub(crate) fn commit_pending(&self) -> anyhow::Result<()> {
        let mut state = self.0.lock();
        let DirectXAtlasState { device, device_context, monochrome_textures,
            polychrome_textures, retired, version_budget, staged_uploads, versioned, .. } = &mut *state;
        if let Some(staged) = staged_uploads {
            staged.commit(device, device_context, monochrome_textures, polychrome_textures);
        }
        if !*versioned { return Ok(()); }
        let _span = crate::ui_interval_probe::Span::new("atlas_version_commit", 0, 0);
        for page in monochrome_textures.iter_mut().chain(polychrome_textures.iter_mut()) {
            let Some(shadow) = page.shadow.as_ref().filter(|s| s.dirty()) else { continue; };
            let bytes = shadow.pixels.len();
            let can_version = version_budget.can_retain(bytes) && retired.try_reserve(1).is_ok();
            let candidate = page_shadow::prepare_commit(can_version,
                || page.create_version(device), || {
                // Covers resource/SRV/allocation failure and the bounded lifetime
                // budget. A complete shadow preserves every earlier live tile.
                // A removed device must not be marked committed or sampled.
                unsafe { device.GetDeviceRemovedReason()?; }
                let _fallback = crate::ui_interval_probe::Span::new("atlas_version_fallback", 0, 0);
                let shadow = page.shadow.as_ref().unwrap();
                unsafe { device_context.UpdateSubresource(&page.texture, 0, None,
                    shadow.pixels.as_ptr() as _, shadow.pitch() as u32, 0); }
                unsafe { device.GetDeviceRemovedReason()?; }
                Ok(())
            })?;
            if let Some((texture, view)) = candidate {
                retired.push((std::mem::replace(&mut page.texture, texture),
                    std::mem::replace(&mut page.view, view)));
                version_budget.retained(bytes);
            }
            page.shadow.as_mut().unwrap().committed();
        }
        Ok(())
    }

    pub(crate) fn handle_device_lost(
        &self,
        device: &ID3D11Device,
        device_context: &ID3D11DeviceContext,
        software: bool,
    ) {
        let mut lock = self.0.lock();
        lock.device = device.clone();
        lock.device_context = device_context.clone();
        lock.monochrome_textures = AtlasTextureList::default();
        lock.polychrome_textures = AtlasTextureList::default();
        lock.tiles_by_key.clear();
        lock.staged_uploads = staged_uploads(software, lock.experiment_requested);
        lock.retired.clear();
        lock.version_budget = VersionBudget::default();
        // All old page/mirror/retained handles are gone before returning the
        // process slot. Another atlas may win this reset's reacquisition.
        lock._experiment_lease = None;
        lock._experiment_lease = ExperimentLease::acquire(lock.experiment_requested);
        lock.versioned = lock._experiment_lease.is_some();
    }
}

fn staged_uploads(software: bool, versioned: bool) -> Option<StagedAtlasUploads> {
    (software
        && !versioned
        && !std::env::var_os("FILESMATE_ATLAS_NO_OVERWRITE").is_some_and(|value| value == "1")
        && !std::env::var_os("FILESMATE_ATLAS_STAGING").is_some_and(|value| value == "0"))
        .then(StagedAtlasUploads::new)
}

impl PlatformAtlas for DirectXAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: &AtlasKey,
        build: &mut dyn FnMut() -> anyhow::Result<
            Option<(Size<DevicePixels>, std::borrow::Cow<'a, [u8]>)>,
        >,
    ) -> anyhow::Result<Option<AtlasTile>> {
        let mut lock = self.0.lock();
        if let Some(tile) = lock.tiles_by_key.get(key) {
            Ok(Some(tile.clone()))
        } else {
            let _miss = crate::ui_interval_probe::Span::new("atlas_miss", 0, 0);
            let built = {
                let _build = crate::ui_interval_probe::Span::new("atlas_build", 0, 0);
                build()?
            };
            let Some((size, mut bytes)) = built else {
                return Ok(None);
            };
            // Validate opt-in input before allocation/key publication. Legacy
            // byte handling is untouched when the experiment is disabled.
            if lock.versioned {
                let bpp = match key.texture_kind() { AtlasTextureKind::Monochrome => 1,
                    AtlasTextureKind::Polychrome => 4 };
                anyhow::ensure!(size.width.0 > 0 && size.height.0 > 0
                    && page_shadow::image_len(size.width.0 as usize, size.height.0 as usize, bpp)
                        == Some(bytes.len()), "invalid atlas tile bytes");
            }
            let allocation_span = crate::ui_interval_probe::Span::new("atlas_allocate", 0, 0);
            let tile = lock
                .allocate(size, key.texture_kind())
                .ok_or_else(|| anyhow::anyhow!("failed to allocate"))?;
            drop(allocation_span);
            if lock.texture(tile.texture_id).shadow.is_some() {
                let texture = lock.texture_mut(tile.texture_id);
                let shadow = texture.shadow.as_mut().unwrap();
                let _copy = crate::ui_interval_probe::Span::new("atlas_shadow_copy", 0, 0);
                if let Err(error) = shadow.write(tile.bounds.left().0 as usize,
                    tile.bounds.top().0 as usize, tile.bounds.size.width.0 as usize,
                    tile.bounds.size.height.0 as usize, &bytes) {
                    // Allocator space remains reserved (as for remove), but no
                    // key is published and its live count must be rolled back.
                    texture.decrement_ref_count();
                    anyhow::bail!(error);
                }
            } else if !lock.staged_uploads.as_mut().is_some_and(|staged| staged.queue(&tile, &mut bytes)) {
                lock.texture(tile.texture_id).upload(&lock.device_context, tile.bounds, &bytes);
            }
            lock.tiles_by_key.insert(key.clone(), tile.clone());
            Ok(Some(tile))
        }
    }

    fn remove(&self, key: &AtlasKey) {
        let mut lock = self.0.lock();

        let Some(tile) = lock.tiles_by_key.remove(key) else {
            return;
        };
        let id = tile.texture_id;
        let reuse_slots = !no_overwrite_enabled();

        let textures = match id.kind {
            AtlasTextureKind::Monochrome => &mut lock.monochrome_textures,
            AtlasTextureKind::Polychrome => &mut lock.polychrome_textures,
        };

        let Some(texture_slot) = textures.textures.get_mut(id.index as usize) else {
            return;
        };

        if let Some(mut texture) = texture_slot.take() {
            texture.decrement_ref_count();
            if texture.is_unreferenced() {
                textures.free_list.push(texture.id.index as usize);
                if let Some(staged) = &mut lock.staged_uploads {
                    staged.discard_texture(id);
                }
            } else {
                // Safely reclaim freed tile slots in shared non-shadow textures
                // so scrolling through thousands of thumbnails does not grow
                // GPU VRAM unboundedly.
                if reuse_slots && !texture.dedicated_large && texture.shadow.is_none() {
                    texture.allocator.deallocate(tile.tile_id.into());
                }
                *texture_slot = Some(texture);
            }
        }
    }
}

impl DirectXAtlasState {
    fn allocate(
        &mut self,
        size: Size<DevicePixels>,
        texture_kind: AtlasTextureKind,
    ) -> Option<AtlasTile> {
        let dedicated = is_large_ephemeral_tile(size, texture_kind);
        if !dedicated {
            let textures = match texture_kind {
                AtlasTextureKind::Monochrome => &mut self.monochrome_textures,
                AtlasTextureKind::Polychrome => &mut self.polychrome_textures,
            };

            if let Some(tile) = textures
                .iter_mut()
                .rev()
                .filter(|texture| !texture.dedicated_large)
                .find_map(|texture| texture.allocate(size))
            {
                return Some(tile);
            }
        }

        let texture = self.push_texture(size, texture_kind, dedicated)?;
        texture.allocate(size)
    }

    fn push_texture(
        &mut self,
        min_size: Size<DevicePixels>,
        kind: AtlasTextureKind,
        dedicated_large: bool,
    ) -> Option<&mut DirectXAtlasTexture> {
        // Small icon and glyph sets rarely fill a 1024² page. Grow to the usual
        // page size on overflow, without resizing tiles or changing sampling.
        let first = match kind {
            AtlasTextureKind::Monochrome => self.monochrome_textures.textures.is_empty(),
            AtlasTextureKind::Polychrome => self.polychrome_textures.textures.is_empty(),
        };
        let edge = if first && min_size.width.0 <= 128 && min_size.height.0 <= 128 {
            DevicePixels(512)
        } else {
            DevicePixels(1024)
        };
        // Max texture size for DirectX. See:
        // https://learn.microsoft.com/en-us/windows/win32/direct3d11/overviews-direct3d-11-resources-limits
        const MAX_ATLAS_SIZE: Size<DevicePixels> = Size {
            width: DevicePixels(16384),
            height: DevicePixels(16384),
        };
        let size = if dedicated_large {
            min_size.min(&MAX_ATLAS_SIZE)
        } else {
            min_size.min(&MAX_ATLAS_SIZE).max(&Size { width: edge, height: edge })
        };
        let pixel_format;
        let bind_flag;
        let bytes_per_pixel;
        match kind {
            AtlasTextureKind::Monochrome => {
                pixel_format = DXGI_FORMAT_R8_UNORM;
                bind_flag = D3D11_BIND_SHADER_RESOURCE;
                bytes_per_pixel = 1;
            }
            AtlasTextureKind::Polychrome => {
                pixel_format = DXGI_FORMAT_B8G8R8A8_UNORM;
                bind_flag = D3D11_BIND_SHADER_RESOURCE;
                bytes_per_pixel = 4;
            }
        }
        let texture_desc = D3D11_TEXTURE2D_DESC {
            Width: size.width.0 as u32,
            Height: size.height.0 as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: pixel_format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind_flag.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture: Option<ID3D11Texture2D> = None;
        unsafe {
            // This only returns None if the device is lost, which we will recreate later.
            // So it's ok to return None here.
            self.device
                .CreateTexture2D(&texture_desc, None, Some(&mut texture))
                .ok()?;
        }
        let texture = texture.unwrap();

        let shadow = if self.versioned {
            let _prepare = crate::ui_interval_probe::Span::new("atlas_shadow_prepare", 0, 0);
            let used: usize = self.monochrome_textures.textures.iter()
                .chain(self.polychrome_textures.textures.iter()).flatten()
                .filter_map(|p| p.shadow.as_ref()).map(|s| s.pixels.len()).sum();
            PageShadow::new(size.width.0 as usize, size.height.0 as usize,
                bytes_per_pixel as usize, used)
        } else { None };
        let texture_list = match kind {
            AtlasTextureKind::Monochrome => &mut self.monochrome_textures,
            AtlasTextureKind::Polychrome => &mut self.polychrome_textures,
        };
        let view = unsafe {
            let mut view = None;
            self.device
                .CreateShaderResourceView(&texture, None, Some(&mut view))
                .ok()?;
            [view]
        };
        let index = texture_list.free_list.pop();
        let atlas_texture = DirectXAtlasTexture {
            id: AtlasTextureId {
                index: index.unwrap_or(texture_list.textures.len()) as u32,
                kind,
            },
            bytes_per_pixel,
            allocator: etagere::BucketedAtlasAllocator::new(size.into()),
            texture,
            view,
            live_atlas_keys: 0,
            dedicated_large,
            desc: texture_desc,
            shadow,
        };
        if let Some(ix) = index {
            texture_list.textures[ix] = Some(atlas_texture);
            texture_list.textures.get_mut(ix).unwrap().as_mut()
        } else {
            texture_list.textures.push(Some(atlas_texture));
            texture_list.textures.last_mut().unwrap().as_mut()
        }
    }

    fn texture_mut(&mut self, id: AtlasTextureId) -> &mut DirectXAtlasTexture {
        let textures = match id.kind {
            AtlasTextureKind::Monochrome => &mut self.monochrome_textures,
            AtlasTextureKind::Polychrome => &mut self.polychrome_textures,
        };
        textures.textures[id.index as usize].as_mut().unwrap()
    }

    fn texture(&self, id: AtlasTextureId) -> &DirectXAtlasTexture {
        let textures = match id.kind {
            crate::AtlasTextureKind::Monochrome => &self.monochrome_textures,
            crate::AtlasTextureKind::Polychrome => &self.polychrome_textures,
        };
        textures[id.index as usize].as_ref().unwrap()
    }
}

impl DirectXAtlasTexture {
    fn create_version(&self, device: &ID3D11Device)
        -> windows::core::Result<(ID3D11Texture2D, [Option<ID3D11ShaderResourceView>; 1])> {
        let shadow = self.shadow.as_ref().unwrap();
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: shadow.pixels.as_ptr() as _,
            SysMemPitch: shadow.pitch() as u32, SysMemSlicePitch: 0 };
        let mut texture = None;
        {
            let _create = crate::ui_interval_probe::Span::new("atlas_version_create", 0, 0);
            unsafe { device.CreateTexture2D(&self.desc, Some(&data), Some(&mut texture))?; }
        }
        let texture = texture.ok_or_else(|| windows::core::Error::from_hresult(
            windows::core::HRESULT(0x80004005u32 as i32)))?;
        let mut view = None;
        {
            let _srv = crate::ui_interval_probe::Span::new("atlas_version_srv", 0, 0);
            unsafe { device.CreateShaderResourceView(&texture, None, Some(&mut view))?; }
        }
        if view.is_none() { return Err(windows::core::Error::from_hresult(
            windows::core::HRESULT(0x80004005u32 as i32))); }
        Ok((texture, [view]))
    }

    fn allocate(&mut self, size: Size<DevicePixels>) -> Option<AtlasTile> {
        let allocation = self.allocator.allocate(size.into())?;
        let tile = AtlasTile {
            texture_id: self.id,
            tile_id: allocation.id.into(),
            bounds: Bounds {
                origin: allocation.rectangle.min.into(),
                size,
            },
            padding: 0,
        };
        self.live_atlas_keys += 1;
        Some(tile)
    }

    fn upload(
        &self,
        device_context: &ID3D11DeviceContext,
        bounds: Bounds<DevicePixels>,
        bytes: &[u8],
    ) {
        // This is called only for a freshly allocated tile on a cache miss.
        // Bucket allocations are never deallocated/reused within a live texture;
        // texture-slot reuse creates a new resource. Do not use this path for edits
        // to an existing tile. Unsupported context interfaces retain the old path.
        static NO_OVERWRITE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let enabled = *NO_OVERWRITE.get_or_init(|| std::env::var_os("FILESMATE_ATLAS_NO_OVERWRITE")
            .is_some_and(|value| value == "1"));
        let context1 = enabled.then(|| device_context.cast::<ID3D11DeviceContext1>().ok()).flatten();
        let _upload = crate::ui_interval_probe::Span::new("atlas_upload", 0, u32::from(context1.is_some()));
        if let Some(context1) = context1 {
            unsafe {
                context1.UpdateSubresource1(&self.texture, 0, Some(&D3D11_BOX {
                    left: bounds.left().0 as u32, top: bounds.top().0 as u32, front: 0,
                    right: bounds.right().0 as u32, bottom: bounds.bottom().0 as u32, back: 1,
                }), bytes.as_ptr() as _, bounds.size.width.to_bytes(self.bytes_per_pixel as u8),
                    0, D3D11_COPY_NO_OVERWRITE.0 as u32);
            }
            return;
        }
        unsafe {
            device_context.UpdateSubresource(
                &self.texture,
                0,
                Some(&D3D11_BOX {
                    left: bounds.left().0 as u32,
                    top: bounds.top().0 as u32,
                    front: 0,
                    right: bounds.right().0 as u32,
                    bottom: bounds.bottom().0 as u32,
                    back: 1,
                }),
                bytes.as_ptr() as _,
                bounds.size.width.to_bytes(self.bytes_per_pixel as u8),
                0,
            );
        }
    }

    fn decrement_ref_count(&mut self) {
        self.live_atlas_keys -= 1;
    }

    fn is_unreferenced(&mut self) -> bool {
        self.live_atlas_keys == 0
    }
}

impl From<Size<DevicePixels>> for etagere::Size {
    fn from(size: Size<DevicePixels>) -> Self {
        etagere::Size::new(size.width.into(), size.height.into())
    }
}

impl From<etagere::Point> for Point<DevicePixels> {
    fn from(value: etagere::Point) -> Self {
        Point {
            x: DevicePixels::from(value.x),
            y: DevicePixels::from(value.y),
        }
    }
}
