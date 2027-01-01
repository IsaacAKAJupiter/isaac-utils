//! Turns pictures into H.264 on the graphics card.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{Error, GUID, Interface, PWSTR, Result};

use crate::signaling;

static MEDIA_FOUNDATION: LazyLock<Result<()>> = LazyLock::new(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) });

/// Media Foundation's hardware encoders may be used from any thread, which Rust can't know.
struct AnyThread<T>(T);
unsafe impl<T> Send for AnyThread<T> {}
unsafe impl<T> Sync for AnyThread<T> {}

struct Inner {
    transform: IMFTransform,
    events: IMFMediaEventGenerator,
    codec: ICodecAPI,
}

pub struct Encoder {
    pub name: String,
    inner: Arc<AnyThread<Inner>>,
    fps: u32,
    /// How many pictures it's ready for.
    wants: Arc<AtomicI32>,
    done: Receiver<()>,
}

/// Changes an encoder's settings while it runs, from any thread.
#[derive(Clone)]
pub struct Controls(Arc<AnyThread<Inner>>);

impl Encoder {
    /// Calls `on_video`, from another thread, with each encoded picture and the time given to `encode`.
    pub fn new(
        device: &ID3D11Device,
        (width, height): (u32, u32),
        fps: u32,
        bitrate: u32,
        mut on_video: impl FnMut(&[u8], Duration) + Send + 'static,
    ) -> std::result::Result<Encoder, signaling::Error> {
        MEDIA_FOUNDATION.clone()?;
        // With two graphics cards, only the one that captures the screen accepts its pictures.
        for activate in hardware_encoders()? {
            let inner = match unsafe { open(&activate, device, width, height, fps, bitrate) } {
                Ok(inner) => Arc::new(AnyThread(inner)),
                Err(e) => {
                    eprintln!("cast: {} doesn't work: {e}", name_of(&activate));
                    continue;
                }
            };
            let wants = Arc::new(AtomicI32::new(0));
            let (finished, done) = channel();
            let (its, wanted) = (inner.clone(), wants.clone());
            std::thread::spawn(move || {
                let _finished = finished; // Dropping it tells that no more video will come.
                if let Err(e) = unsafe { run(&its.0, &wanted, &mut on_video) } {
                    eprintln!("cast: encoder ended: {e}");
                }
            });
            return Ok(Encoder { name: name_of(&activate), inner, fps, wants, done });
        }
        Err(signaling::Error::Rejected(
            "This PC's graphics card can't make the video (H.264). Casting only sound still works.".into(),
        ))
    }

    /// Whether it can take another picture.
    pub fn is_ready(&self) -> bool {
        self.wants.load(Ordering::Acquire) > 0
    }

    /// Takes an NV12 texture. Only call it when ready.
    pub fn encode(&self, picture: &ID3D11Texture2D, at: Duration) -> Result<()> {
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, picture, 0, false)?;
            buffer.SetCurrentLength(buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime((at.as_nanos() / 100) as i64)?;
            sample.SetSampleDuration(10_000_000 / self.fps as i64)?;
            self.wants.fetch_sub(1, Ordering::AcqRel);
            self.inner.0.transform.ProcessInput(0, &sample, 0)
        }
    }

    pub fn controls(&self) -> Controls {
        Controls(self.inner.clone())
    }
}

impl Controls {
    pub fn set_bitrate(&self, bitrate: u32) -> signaling::Result<()> {
        Ok(set(&self.0.0.codec, &CODECAPI_AVEncCommonMeanBitRate, bitrate)?)
    }

    /// Makes the next picture one that can be shown without any before it.
    pub fn force_keyframe(&self) -> signaling::Result<()> {
        Ok(set(&self.0.0.codec, &CODECAPI_AVEncVideoForceKeyFrame, 1u32)?)
    }
}

impl Drop for Encoder {
    /// Waits until no more video will come.
    fn drop(&mut self) {
        unsafe {
            let transform = &self.inner.0.transform;
            let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
        }
        let _ = self.done.recv_timeout(Duration::from_secs(2));
    }
}

fn set(codec: &ICodecAPI, what: &GUID, value: impl Into<VARIANT>) -> Result<()> {
    unsafe { codec.SetValue(what, &value.into()) }
}

fn hardware_encoders() -> Result<Vec<IMFActivate>> {
    let of = |format| MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: format };
    unsafe {
        let (mut list, mut count) = (std::ptr::null_mut(), 0);
        let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            flags,
            Some(&of(MFVideoFormat_NV12)),
            Some(&of(MFVideoFormat_H264)),
            &mut list,
            &mut count,
        )?;
        let found = (0..count as usize).filter_map(|i| list.add(i).read()).collect();
        CoTaskMemFree(Some(list.cast()));
        Ok(found)
    }
}

fn name_of(activate: &IMFActivate) -> String {
    unsafe {
        let (mut name, mut length) = (PWSTR::null(), 0);
        if activate.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut name, &mut length).is_err() {
            return String::new();
        }
        let text = name.to_string().unwrap_or_default();
        CoTaskMemFree(Some(name.0.cast()));
        text
    }
}

unsafe fn open(
    activate: &IMFActivate,
    device: &ID3D11Device,
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
) -> Result<Inner> {
    unsafe {
        let transform: IMFTransform = activate.ActivateObject()?;
        let attributes = transform.GetAttributes()?;
        attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
        attributes.SetUINT32(&MF_LOW_LATENCY, 1)?;

        let (mut token, mut manager) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.ok_or_else(Error::empty)?;
        manager.ResetDevice(device, token)?;
        transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?; // Keeps its own reference.

        let codec: ICodecAPI = transform.cast()?;
        // Not every encoder knows all of these.
        let _ = set(&codec, &CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_CBR.0 as u32);
        let _ = set(&codec, &CODECAPI_AVEncCommonMeanBitRate, bitrate);
        let _ = set(&codec, &CODECAPI_AVLowLatencyMode, true);
        let _ = set(&codec, &CODECAPI_AVEncMPVDefaultBPictureCount, 0u32);
        // Full pictures are big, so they're only made when the receiver asks.
        let _ = set(&codec, &CODECAPI_AVEncMPVGOPSize, fps * 600);

        let output = media_type(&MFVideoFormat_H264, width, height, fps)?;
        output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
        output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32)?;
        transform.SetOutputType(0, &output, 0)?;
        transform.SetInputType(0, &media_type(&MFVideoFormat_NV12, width, height, fps)?, 0)?;
        let events = transform.cast()?;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok(Inner { transform, events, codec })
    }
}

unsafe fn media_type(format: &GUID, width: u32, height: u32, fps: u32) -> Result<IMFMediaType> {
    let pair = |a: u32, b: u32| (a as u64) << 32 | b as u64;
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, format)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pair(width, height))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pair(fps, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(t)
    }
}

#[allow(non_upper_case_globals)] // Names from Windows.
unsafe fn run(inner: &Inner, wants: &AtomicI32, on_video: &mut impl FnMut(&[u8], Duration)) -> Result<()> {
    loop {
        let event = unsafe { inner.events.GetEvent(Default::default())?.GetType()? };
        match MF_EVENT_TYPE(event as i32) {
            METransformNeedInput => drop(wants.fetch_add(1, Ordering::AcqRel)),
            METransformHaveOutput => unsafe { output(inner, on_video)? },
            METransformDrainComplete => return Ok(()),
            _ => {}
        }
    }
}

unsafe fn output(inner: &Inner, on_video: &mut impl FnMut(&[u8], Duration)) -> Result<()> {
    unsafe {
        let mut out = [MFT_OUTPUT_DATA_BUFFER::default()];
        let result = inner.transform.ProcessOutput(0, &mut out, &mut 0);
        let [out] = out;
        drop(ManuallyDrop::into_inner(out.pEvents));
        let sample = ManuallyDrop::into_inner(out.pSample);
        result?;
        let sample = sample.ok_or_else(Error::empty)?;
        let at = Duration::from_nanos(sample.GetSampleTime()? as u64 * 100);
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut data, mut length) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut data, None, Some(&mut length))?;
        on_video(std::slice::from_raw_parts(data, length as usize), at);
        buffer.Unlock()
    }
}
