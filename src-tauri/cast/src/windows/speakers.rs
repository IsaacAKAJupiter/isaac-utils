//! Hears whatever the PC plays.

use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::*;
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::*;
use windows::core::Result;

use crate::signaling;
use crate::sound::RATE;

use super::UrgentThread;

pub struct Speakers {
    devices: IMMDeviceEnumerator,
    id: String,
    client: IAudioClient,
    reader: IAudioCaptureClient,
    checked: Instant,
    _urgent: UrgentThread,
}

impl Speakers {
    pub fn open() -> Result<Speakers> {
        let urgent = UrgentThread::new("Pro Audio");
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let (device, id) = default_speakers(&devices)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            // Windows converts from whatever the speakers use.
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
                nChannels: 2,
                nSamplesPerSec: RATE as u32,
                nAvgBytesPerSec: 8 * RATE as u32,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            const BUFFER: i64 = 2_000_000; // 200 ms, in units of 100 ns.
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, &format, None)?;
            let reader: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            Ok(Speakers { devices, id, client, reader, checked: Instant::now(), _urgent: urgent })
        }
    }

    /// Adds what was played since the last time, as left and right samples. After an error they have to be opened again.
    pub fn read(&mut self, waiting: &mut Vec<f32>) -> std::result::Result<(), signaling::Error> {
        if self.checked.elapsed() > Duration::from_secs(1) {
            self.checked = Instant::now();
            if unsafe { default_speakers(&self.devices)?.1 } != self.id {
                return Err(signaling::Error::Broken("Windows now plays through another device".into()));
            }
        }
        Ok(unsafe { read(&self.reader, waiting)? })
    }
}

impl Drop for Speakers {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

unsafe fn read(reader: &IAudioCaptureClient, waiting: &mut Vec<f32>) -> Result<()> {
    unsafe {
        while reader.GetNextPacketSize()? > 0 {
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            reader.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            let samples = frames as usize * 2;
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || samples == 0 {
                waiting.resize(waiting.len() + samples, 0.0);
            } else {
                waiting.extend_from_slice(std::slice::from_raw_parts(data.cast(), samples));
            }
            reader.ReleaseBuffer(frames)?;
        }
        Ok(())
    }
}

unsafe fn default_speakers(devices: &IMMDeviceEnumerator) -> Result<(IMMDevice, String)> {
    unsafe {
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let text = device.GetId()?;
        let id = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0.cast()));
        Ok((device, id))
    }
}
