//! Copies the desktop to video-ready pictures, all on the graphics card.

use std::mem::ManuallyDrop;
use std::time::Duration;

use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::DeleteObject;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Error, Interface, Result};

use crate::signaling;

pub struct Screen {
    pub device: ID3D11Device,
    context: ID3D11DeviceContext,
    video_context: ID3D11VideoContext,
    duplication: IDXGIOutputDuplication,
    area: RECT,

    // The desktop without and with the mouse pointer.
    clean: ID3D11Texture2D,
    drawn: ID3D11Texture2D,
    drawn_surface: IDXGISurface1,

    processor: ID3D11VideoProcessor,
    input: ID3D11VideoProcessorInputView,
    /// Several, because the encoder may still be reading the last ones.
    pictures: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    next: usize,
    pub size: (u32, u32),
}

/// For functions that hand over an object through their last argument.
fn made<T>(call: impl FnOnce(Option<*mut Option<T>>) -> Result<()>) -> Result<T> {
    let mut out = None;
    call(Some(&mut out))?;
    out.ok_or_else(Error::empty)
}

impl Screen {
    /// Captures a monitor, such as \\.\DISPLAY1, or the main one if that's empty, at a size of at most `long_side`.
    pub fn new(monitor: &str, long_side: u32) -> std::result::Result<Screen, signaling::Error> {
        let rejected = |text: &str| signaling::Error::Rejected(text.into());
        unsafe {
            let (mut device, mut context) = (None, None);
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let (device, context) = (device.ok_or_else(Error::empty)?, context.ok_or_else(Error::empty)?);
            // The encoder uses the graphics card from its own threads.
            let _ = context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let dxgi: IDXGIDevice = device.cast()?;
            let _ = dxgi.SetGPUThreadPriority(7); // The highest. Keeps up while something else uses the graphics card.
            let adapter = dxgi.GetAdapter()?;
            let mut i = 0;
            let (output, desc) = loop {
                let output = adapter
                    .EnumOutputs(i)
                    .map_err(|_| rejected("That monitor isn't connected any more. Pick another one."))?;
                let desc = output.GetDesc()?;
                let name = String::from_utf16_lossy(&desc.DeviceName);
                // The main one is where Windows counts from.
                let is_main = (desc.DesktopCoordinates.left, desc.DesktopCoordinates.top) == (0, 0);
                let is_it = if monitor.is_empty() { is_main } else { name.trim_end_matches('\0') == monitor };
                if is_it {
                    break (output, desc);
                }
                i += 1;
            };
            if desc.Rotation.0 > DXGI_MODE_ROTATION_IDENTITY.0 {
                return Err(rejected("Casting a monitor that is turned sideways doesn't work yet. Pick another one."));
            }
            let area = desc.DesktopCoordinates;
            let (width, height) = ((area.right - area.left) as u32, (area.bottom - area.top) as u32);
            // Fails on the lock and admin prompt screens.
            let duplication = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;

            let texture = |width, height, format, bind: D3D11_BIND_FLAG, misc: D3D11_RESOURCE_MISC_FLAG| {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BindFlags: bind.0 as u32,
                    MiscFlags: misc.0 as u32,
                    ..Default::default()
                };
                made(|out| device.CreateTexture2D(&desc, None, out))
            };
            let bgra = DXGI_FORMAT_B8G8R8A8_UNORM;
            let clean = texture(width, height, bgra, D3D11_BIND_RENDER_TARGET, Default::default())?;
            let drawn = texture(width, height, bgra, D3D11_BIND_RENDER_TARGET, D3D11_RESOURCE_MISC_GDI_COMPATIBLE)?;

            // Scaling and conversion to NV12, the format encoders take.
            let long = width.max(height);
            let scaled = |side: u32| if long > long_side { side * long_side / long } else { side } & !1;
            let size = (scaled(width), scaled(height));
            let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
            let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: width,
                InputHeight: height,
                OutputFrameRate: rate,
                OutputWidth: size.0,
                OutputHeight: size.1,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            };
            let video_device: ID3D11VideoDevice = device.cast()?;
            let video_context: ID3D11VideoContext = context.cast()?;
            let processors = video_device.CreateVideoProcessorEnumerator(&content)?;
            let processor = video_device.CreateVideoProcessor(&processors, 0)?;
            let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let input = made(|out| video_device.CreateVideoProcessorInputView(&drawn, &processors, &desc, out))?;
            // Full-range RGB in, BT.709 limited range out.
            let limited_709 = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 1 << 2 | 1 << 4 };
            video_context.VideoProcessorSetStreamColorSpace(&processor, 0, &Default::default());
            video_context.VideoProcessorSetOutputColorSpace(&processor, &limited_709);
            video_context.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            let pictures = (0..6)
                .map(|_| {
                    let bind = D3D11_BIND_RENDER_TARGET | D3D11_BIND_VIDEO_ENCODER;
                    let picture = texture(size.0, size.1, DXGI_FORMAT_NV12, bind, Default::default())?;
                    let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                        ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                        ..Default::default()
                    };
                    let view =
                        made(|out| video_device.CreateVideoProcessorOutputView(&picture, &processors, &desc, out))?;
                    Ok((picture, view))
                })
                .collect::<Result<_>>()?;
            let drawn_surface = drawn.cast()?;
            Ok(Screen {
                device,
                context,
                video_context,
                duplication,
                area,
                clean,
                drawn,
                drawn_surface,
                processor,
                input,
                pictures,
                next: 0,
                size,
            })
        }
    }

    /// Takes over whatever changed on the screen, waiting for a change if there is none yet, and returns whether
    /// anything did. After an error the screen has to be opened again, maybe at another size.
    pub fn update(&mut self, wait: Duration) -> Result<bool> {
        unsafe {
            let (mut info, mut resource) = (Default::default(), None);
            match self.duplication.AcquireNextFrame(wait.as_millis() as u32, &mut info, &mut resource) {
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
                other => other?,
            }
            if let Some(resource) = resource
                && info.LastPresentTime != 0
            {
                self.context.CopyResource(&self.clean, &resource.cast::<ID3D11Texture2D>()?);
            }
            self.duplication.ReleaseFrame()?;
            Ok(true)
        }
    }

    /// The latest screen as an NV12 texture, which stays valid for a few more calls.
    pub fn picture(&mut self) -> Result<&ID3D11Texture2D> {
        unsafe {
            self.context.CopyResource(&self.drawn, &self.clean);
            let _ = self.draw_pointer();
            let (picture, view) = &self.pictures[self.next];
            self.next = (self.next + 1) % self.pictures.len();
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(self.input.clone())),
                ..Default::default()
            };
            let result = self.video_context.VideoProcessorBlt(&self.processor, view, 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result.map(|_| picture)
        }
    }

    /// The pointer isn't part of what Windows hands over.
    fn draw_pointer(&self) -> Result<()> {
        unsafe {
            let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
            GetCursorInfo(&mut info)?;
            if info.flags != CURSOR_SHOWING {
                return Ok(());
            }
            let mut icon = ICONINFO::default();
            GetIconInfo(info.hCursor.into(), &mut icon)?;
            let _ = DeleteObject(icon.hbmMask.into());
            let _ = DeleteObject(icon.hbmColor.into()); // Without one, this does nothing.
            let dc = self.drawn_surface.GetDC(false)?;
            let x = info.ptScreenPos.x - self.area.left - icon.xHotspot as i32;
            let y = info.ptScreenPos.y - self.area.top - icon.yHotspot as i32;
            let drawn = DrawIconEx(dc, x, y, info.hCursor.into(), 0, 0, 0, None, DI_NORMAL);
            self.drawn_surface.ReleaseDC(None)?;
            drawn
        }
    }
}
