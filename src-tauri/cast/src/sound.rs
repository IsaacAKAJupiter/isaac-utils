//! Hands over whatever the PC plays, as Opus.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::*;
use windows::core::{Error, Result};

use crate::picture::UrgentThread;

const RATE: usize = 48_000;
/// 20 ms.
pub const FRAME: usize = RATE / 50;
const BITRATE: i32 = 160_000;

/// Calls `on_sound` with every 20 ms while `go_on` says so.
pub fn capture(mut on_sound: impl FnMut(&[u8]), go_on: impl Fn() -> bool) -> std::result::Result<(), opus::Error> {
    let _urgent = UrgentThread::new("Pro Audio");
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let mut encoder = opus::Encoder::new(RATE as u32, opus::Channels::Stereo, opus::Application::Audio)?;
    encoder.set_bitrate(opus::Bitrate::Bits(BITRATE))?;
    let mut packet = [0; 1500];
    while go_on() {
        // Starts over when the speakers change or are unplugged.
        let result = listen(
            |frame| match encoder.encode_float(frame, &mut packet) {
                Ok(length) => on_sound(&packet[..length]),
                Err(e) => eprintln!("cast: sound: {e}"),
            },
            &go_on,
        );
        if let Err(e) = result {
            eprintln!("cast: sound: {e}");
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    Ok(())
}

/// Windows gives nothing while nothing plays, so gaps are filled with silence.
fn listen(mut on_frame: impl FnMut(&[f32]), go_on: &impl Fn() -> bool) -> Result<()> {
    unsafe {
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
        let flags =
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        const BUFFER: i64 = 2_000_000; // 200 ms, in units of 100 ns.
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, &format, None)?;
        let reader: IAudioCaptureClient = client.GetService()?;
        client.Start()?;

        let mut waiting = Vec::new();
        let (mut begin, mut sent, mut checked) = (Instant::now(), 0, Instant::now());
        while go_on() {
            std::thread::sleep(Duration::from_millis(5));
            if checked.elapsed() > Duration::from_secs(1) {
                checked = Instant::now();
                if default_speakers(&devices)?.1 != id {
                    return Err(Error::new(E_FAIL, "Windows now plays through another device"));
                }
            }
            read(&reader, &mut waiting)?;
            let due = (begin.elapsed().as_secs_f64() * RATE as f64) as usize;
            let late = due.saturating_sub(sent + waiting.len() / 2);
            if late > RATE {
                (begin, sent) = (Instant::now(), 0); // The PC was asleep.
            } else if late > RATE / 10 {
                waiting.resize(waiting.len() + late * 2, 0.0);
            }
            let whole = waiting.len() / (FRAME * 2);
            waiting.chunks_exact(FRAME * 2).for_each(&mut on_frame);
            waiting.drain(..whole * FRAME * 2);
            sent += whole * FRAME;
        }
        client.Stop()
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
