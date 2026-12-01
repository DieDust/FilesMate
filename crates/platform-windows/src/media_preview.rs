//! Native read-only media adapter. Used only in the bounded decoder process.
use fm_contracts::{LocatedFile, VideoEncoding};
use std::{
    cell::OnceCell,
    fs::File,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::{
    Foundation::{TimeSpan, TypedEventHandler},
    Graphics::DirectX::Direct3D11::IDirect3DSurface,
    Media::{
        Core::MediaSource,
        Playback::{
            MediaPlaybackItem, MediaPlaybackState, MediaPlayer, MediaPlayerFailedEventArgs,
        },
    },
    Storage::Streams::IRandomAccessStream,
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, HMODULE},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::*,
            Dxgi::{Common::*, IDXGIAdapter, IDXGISurface},
        },
        System::WinRT::{
            BSOS_DEFAULT, CreateRandomAccessStreamOverStream,
            Direct3D11::CreateDirect3D11SurfaceFromDXGISurface, RO_INIT_MULTITHREADED,
            RoInitialize, RoUninitialize,
        },
    },
    core::{Error, HSTRING, IInspectable, Interface, Result},
};

struct Apartment;
impl Apartment {
    fn new() -> Result<Self> {
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            RoUninitialize();
        }
    }
}

#[derive(Debug, Clone)]
pub struct State {
    pub opened: bool,
    pub playing: bool,
    pub ended: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub has_audio: bool,
    pub encoding: Option<VideoEncoding>,
    pub can_seek: bool,
    pub volume: f64,
    pub muted: bool,
    pub error: Option<String>,
}
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

struct Surface {
    _device: ID3D11Device,
    context: ID3D11DeviceContext,
    output: ID3D11Texture2D,
    readback: ID3D11Texture2D,
    surface: IDirect3DSurface,
    width: u32,
    height: u32,
}
impl Surface {
    fn new(width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0 || width > 500 || height > 500 {
            return Err(Error::new(
                E_INVALIDARG,
                "Media display dimensions exceed budget",
            ));
        }
        let mut device = None;
        let mut context = None;
        let create = |driver,
                      device: &mut Option<ID3D11Device>,
                      context: &mut Option<ID3D11DeviceContext>| unsafe {
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(device),
                None,
                Some(context),
            )
        };
        if create(D3D_DRIVER_TYPE_HARDWARE, &mut device, &mut context).is_err() {
            create(D3D_DRIVER_TYPE_WARP, &mut device, &mut context)?;
        }
        let device = device.ok_or_else(|| Error::new(E_FAIL, "No native D3D device"))?;
        let context = context.ok_or_else(|| Error::new(E_FAIL, "No native D3D context"))?;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let mut output = None;
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut output))?;
        }
        let output = output.ok_or_else(|| Error::new(E_FAIL, "No video output texture"))?;
        let dxgi: IDXGISurface = output.cast()?;
        let surface: IDirect3DSurface =
            unsafe { CreateDirect3D11SurfaceFromDXGISurface(&dxgi)? }.cast()?;
        let staging = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..desc
        };
        let mut readback = None;
        unsafe {
            device.CreateTexture2D(&staging, None, Some(&mut readback))?;
        }
        Ok(Self {
            _device: device,
            context,
            output,
            readback: readback.ok_or_else(|| Error::new(E_FAIL, "No video staging texture"))?,
            surface,
            width,
            height,
        })
    }
    fn copy(&self, player: &MediaPlayer) -> Result<Frame> {
        player.CopyFrameToVideoSurface(&self.surface)?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context.CopyResource(&self.readback, &self.output);
            self.context
                .Map(&self.readback, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }
        let row_bytes = self.width as usize * 4;
        if mapped.pData.is_null()
            || (mapped.RowPitch as usize) < row_bytes
            || mapped.RowPitch > 16 * 1024 * 1024
        {
            unsafe {
                self.context.Unmap(&self.readback, 0);
            }
            return Err(Error::new(E_FAIL, "Invalid native video row pitch"));
        }
        let mut bgra = vec![0u8; row_bytes * self.height as usize];
        for y in 0..self.height as usize {
            unsafe {
                let row = std::slice::from_raw_parts(
                    (mapped.pData as *const u8).add(y * mapped.RowPitch as usize),
                    row_bytes,
                );
                bgra[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(row);
            }
        }
        unsafe {
            self.context.Unmap(&self.readback, 0);
        }
        Ok(Frame {
            width: self.width,
            height: self.height,
            bgra,
        })
    }
}

pub struct Player {
    player: MediaPlayer,
    source: MediaSource,
    item: MediaPlaybackItem,
    opened: Arc<AtomicBool>,
    frame_available: Arc<AtomicBool>,
    ended: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
    encoding: OnceCell<Option<VideoEncoding>>,
    tokens: [i64; 4],
    surface: Option<Surface>,
    closed: bool,
    _stream: IRandomAccessStream,
    _lease: File,
    // Drop COM/WinRT objects before uninitializing the owning apartment.
    _apartment: Apartment,
}
impl Player {
    pub fn open(file: &LocatedFile, volume: f64, muted: bool) -> Result<Self> {
        if !volume.is_finite() || !(0.0..=1.0).contains(&volume) {
            return Err(Error::new(E_INVALIDARG, "Invalid media volume"));
        }
        let lease = crate::source_lease(&file.path, false)
            .map_err(|e| Error::new(E_FAIL, e.to_string()))?;
        if crate::identity(&lease).map_err(|e| Error::new(E_FAIL, e.to_string()))? != file.id {
            return Err(Error::new(E_FAIL, "Media source identity changed"));
        }
        let apartment = Apartment::new()?;
        let player = MediaPlayer::new()?;
        player.SetAutoPlay(false)?;
        player.CommandManager()?.SetIsEnabled(false)?;
        player.SetIsVideoFrameServerEnabled(true)?;
        player.SetVolume(volume)?;
        player.SetIsMuted(muted)?;
        let opened = Arc::new(AtomicBool::new(false));
        let frames = Arc::new(AtomicBool::new(false));
        let ended = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));
        let flag = opened.clone();
        let t0 = player.MediaOpened(&TypedEventHandler::<MediaPlayer, IInspectable>::new(
            move |_, _| {
                flag.store(true, Ordering::Release);
                Ok(())
            },
        ))?;
        let flag = frames.clone();
        let t1 = player.VideoFrameAvailable(
            &TypedEventHandler::<MediaPlayer, IInspectable>::new(move |_, _| {
                flag.store(true, Ordering::Release);
                Ok(())
            }),
        )?;
        let flag = ended.clone();
        let t2 = player.MediaEnded(&TypedEventHandler::<MediaPlayer, IInspectable>::new(
            move |_, _| {
                flag.store(true, Ordering::Release);
                Ok(())
            },
        ))?;
        let errors = error.clone();
        let t3 = player.MediaFailed(
            &TypedEventHandler::<MediaPlayer, MediaPlayerFailedEventArgs>::new(move |_, args| {
                let message = args
                    .as_ref()
                    .and_then(|a| a.ErrorMessage().ok())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "Native media playback failed".into());
                if let Ok(mut e) = errors.lock() {
                    if e.is_none() {
                        *e = Some(message.chars().take(512).collect());
                    }
                }
                Ok(())
            }),
        )?;
        let stream: IRandomAccessStream = unsafe {
            CreateRandomAccessStreamOverStream(
                &crate::media_stream::from_file(&lease)?,
                BSOS_DEFAULT,
            )?
        };
        let extension = file
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mime = match extension.as_str() {
            "mp4" | "m4v" => "video/mp4",
            "mov" => "video/quicktime",
            "wmv" => "video/x-ms-wmv",
            "avi" => "video/x-msvideo",
            "mkv" => "video/x-matroska",
            "webm" => "video/webm",
            "wav" => "audio/wav",
            "mp3" => "audio/mpeg",
            "flac" => "audio/flac",
            "m4a" => "audio/mp4",
            "aac" => "audio/aac",
            "wma" => "audio/x-ms-wma",
            "ogg" => "audio/ogg",
            _ => "application/octet-stream",
        };
        let source = MediaSource::CreateFromStream(&stream, &HSTRING::from(mime))?;
        let item = MediaPlaybackItem::Create(&source)?;
        // Construct ownership before setting source, so failed load also closes the player.
        let result = Self {
            player,
            source,
            item,
            opened,
            frame_available: frames,
            ended,
            error,
            encoding: OnceCell::new(),
            tokens: [t0, t1, t2, t3],
            surface: None,
            closed: false,
            _stream: stream,
            _lease: lease,
            _apartment: apartment,
        };
        result.player.SetSource(&result.item)?;
        Ok(result)
    }
    /// Runs on the native owner thread. Acknowledgement is sent only after this and Drop.
    pub fn shutdown(&mut self) -> Result<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let _ = self.player.Pause();
        let _ = self.player.RemoveMediaOpened(self.tokens[0]);
        let _ = self.player.RemoveVideoFrameAvailable(self.tokens[1]);
        let _ = self.player.RemoveMediaEnded(self.tokens[2]);
        let _ = self.player.RemoveMediaFailed(self.tokens[3]);
        self.surface = None;
        let detached = self
            .player
            .SetSource(None::<&windows::Media::Playback::IMediaPlaybackSource>);
        let player = self.player.Close();
        let source = self.source.Close();
        let stream = self._stream.Close();
        detached.and(player).and(source).and(stream)
    }
    pub fn state(&self) -> Result<State> {
        let session = self.player.PlaybackSession()?;
        let opened = self.opened.load(Ordering::Acquire);
        let width = session.NaturalVideoWidth()?;
        Ok(State {
            opened,
            playing: session.PlaybackState()? == MediaPlaybackState::Playing,
            ended: self.ended.load(Ordering::Acquire),
            position_ms: (session.Position()?.Duration.max(0) / 10_000) as u64,
            duration_ms: (session.NaturalDuration()?.Duration.max(0) / 10_000) as u64,
            width,
            height: session.NaturalVideoHeight()?,
            has_audio: self.item.AudioTracks()?.Size()? > 0,
            encoding: if opened && width > 0 {
                self.encoding.get_or_init(|| {
                    let track = self.item.VideoTracks().ok()?.GetAt(0).ok()?;
                    let properties = track.GetEncodingProperties().ok()?;
                    let codec = properties.Subtype().ok()?.to_string();
                    let frame_rate = properties.FrameRate().ok().and_then(|rate| {
                        let (n, d) = (rate.Numerator().ok()?, rate.Denominator().ok()?);
                        (n != 0 && d != 0).then_some((n, d))
                    });
                    Some(VideoEncoding { codec, frame_rate })
                }).clone()
            } else { None },
            can_seek: session.CanSeek()?,
            volume: self.player.Volume()?,
            muted: self.player.IsMuted()?,
            error: self.error.lock().ok().and_then(|e| e.clone()),
        })
    }
    pub fn play(&self) -> Result<()> {
        if self.ended.swap(false, Ordering::AcqRel) {
            self.player
                .PlaybackSession()?
                .SetPosition(TimeSpan { Duration: 0 })?;
        }
        self.player.Play()
    }
    pub fn pause(&self) -> Result<()> {
        self.player.Pause()
    }
    pub fn seek(&self, milliseconds: u64) -> Result<()> {
        let session = self.player.PlaybackSession()?;
        if !session.CanSeek()? {
            return Err(Error::new(E_INVALIDARG, "Media cannot seek"));
        }
        let duration = (session.NaturalDuration()?.Duration.max(0) / 10_000) as u64;
        if milliseconds > duration || milliseconds > i64::MAX as u64 / 10_000 {
            return Err(Error::new(E_INVALIDARG, "Seek exceeds media duration"));
        }
        self.ended.store(false, Ordering::Release);
        session.SetPosition(TimeSpan {
            Duration: milliseconds as i64 * 10_000,
        })
    }
    pub fn volume(&self, value: f64) -> Result<()> {
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err(Error::new(E_INVALIDARG, "Invalid media volume"));
        }
        self.player.SetVolume(value)
    }
    pub fn muted(&self, value: bool) -> Result<()> {
        self.player.SetIsMuted(value)
    }
    pub fn frame(&mut self) -> Result<Option<Frame>> {
        if !self.frame_available.swap(false, Ordering::AcqRel) {
            return Ok(None);
        }
        let state = self.state()?;
        if state.width == 0 || state.height == 0 {
            return Ok(None);
        }
        let factor = (500.0f64 / state.width as f64)
            .min(500.0 / state.height as f64)
            .min(1.0);
        let width = (state.width as f64 * factor).floor().max(1.0) as u32;
        let height = (state.height as f64 * factor).floor().max(1.0) as u32;
        if self
            .surface
            .as_ref()
            .is_none_or(|s| s.width != width || s.height != height)
        {
            self.surface = Some(Surface::new(width, height)?);
        }
        self.surface.as_ref().unwrap().copy(&self.player).map(Some)
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}
