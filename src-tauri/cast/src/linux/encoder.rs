//! Finds out how this PC can make H.264 with GStreamer.

use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use gstreamer::prelude::*;
use gstreamer::{self as gst, ElementFactory};
use gstreamer_app::AppSink;
use gstreamer_video::UpstreamForceKeyUnitEvent;

use crate::caster::EncoderState;
use crate::signaling::{Error, Result};

use super::stream::Video;

/// A way to get from the screen to H.264.
pub struct Encoder {
    pub name: &'static str,
    pub element: &'static str,
    /// Makes the picture what the encoder takes.
    pub convert: &'static str,
    pub takes: &'static str,
    pub options: &'static str,
    /// How many bits the encoder counts as one.
    unit: u32,
    on_card: bool,
}

const VA: &str = "rate-control=cbr b-frames=0 ref-frames=1 target-usage=6 key-int-max=1024";
const NVIDIA: &str = "preset=p4 tune=ultra-low-latency zerolatency=true rc-mode=cbr gop-size=-1 bframes=0";
const CONVERT: &str = "videoconvertscale n-threads=2";

/// In order of preference.
#[rustfmt::skip]
const ENCODERS: [Encoder; 6] = [
    // AMD and Intel.
    Encoder { name: "VA-API", element: "vah264enc", convert: "vapostproc", takes: "video/x-raw(memory:VAMemory),format=NV12", options: VA, unit: 1000, on_card: true },
    Encoder { name: "VA-API, low power", element: "vah264lpenc", convert: "vapostproc", takes: "video/x-raw(memory:VAMemory),format=NV12", options: VA, unit: 1000, on_card: true },
    // NVIDIA.
    Encoder { name: "NVENC", element: "nvh264enc", convert: "glupload ! glcolorconvert ! glcolorscale", takes: "video/x-raw(memory:GLMemory),format=RGBA", options: NVIDIA, unit: 1000, on_card: true },
    Encoder { name: "NVENC, copying", element: "nvh264enc", convert: CONVERT, takes: "video/x-raw,format=NV12", options: NVIDIA, unit: 1000, on_card: true },
    // On the processor.
    Encoder { name: "x264", element: "x264enc", convert: CONVERT, takes: "video/x-raw,format=I420", options: "tune=zerolatency speed-preset=ultrafast key-int-max=1024", unit: 1000, on_card: false },
    // This one goes far over the bitrate unless it may skip pictures.
    Encoder { name: "OpenH264", element: "openh264enc", convert: CONVERT, takes: "video/x-raw,format=I420", options: "complexity=low rate-control=bitrate enable-frame-skip=true scene-change-detection=false gop-size=1024", unit: 1, on_card: false },
];

static FOUND: OnceLock<std::result::Result<&Encoder, String>> = OnceLock::new();

/// Returns the best one that works here. Takes a moment the first time.
pub fn find_encoder() -> Result<&'static Encoder> {
    let found = FOUND.get_or_init(|| {
        let mut problems = String::new();
        let only = std::env::var("ISAAC_UTILS_ENCODER").ok(); // For testing.
        let found = ENCODERS.iter().filter(|e| only.as_ref().is_none_or(|only| only == e.name)).find(|encoder| {
            let result = encoder.test();
            if let Err(e) = &result {
                problems += &format!("\n  {}: {e}", encoder.name);
            }
            result.is_ok()
        });
        eprintln!("cast: encodes with {}{problems}", found.map_or("nothing", |e| e.name));
        found.ok_or(problems)
    });
    found
        .as_ref()
        .copied()
        .map_err(|_| Error::Rejected("This computer can't cast its screen yet, because no video encoder works.".into()))
}

pub fn encoder_state() -> EncoderState {
    match FOUND.get() {
        None => EncoderState::Checking,
        Some(Err(_)) => EncoderState::Missing,
        Some(Ok(encoder)) if !encoder.on_card && has_card(Path::new("/")) => EncoderState::Processor,
        Some(Ok(_)) => EncoderState::Fine,
    }
}

impl Encoder {
    /// Uses a made-up picture, as connecting to the screen again and again confuses some desktops.
    fn test(&self) -> Result<()> {
        gst::init()?;
        for element in ["pipewiresrc", self.element] {
            if ElementFactory::find(element).is_none() {
                return Err(Error::Broken(format!("there is no {element}")));
            }
        }
        let source = "videotestsrc name=screen num-buffers=30 ! video/x-raw,format=BGRx,width=640,height=360";
        let video = Video::new(source, self)?;
        video.play()?;
        match video.next(Duration::from_secs(5))? {
            Some(_) => Ok(()),
            None => Err(Error::Broken("no picture came".into())),
        }
    }

    pub fn controls(&self, encoder: gst::Element, sink: AppSink) -> Controls {
        Controls { encoder, sink, unit: self.unit }
    }
}

/// Changes an encoder's settings while it runs, from any thread.
#[derive(Clone)]
pub struct Controls {
    encoder: gst::Element,
    sink: AppSink,
    unit: u32,
}

impl Controls {
    pub fn set_bitrate(&self, bitrate: u32) -> Result<()> {
        self.encoder.set_property("bitrate", bitrate / self.unit);
        Ok(())
    }

    /// Makes the next picture one that can be shown without any before it.
    pub fn force_keyframe(&self) -> Result<()> {
        match self.sink.send_event(UpstreamForceKeyUnitEvent::builder().all_headers(true).build()) {
            true => Ok(()),
            false => Err(Error::Broken("it takes no requests for a keyframe".into())),
        }
    }
}

/// Whether there is a graphics card, apart from the made-up ones of virtual machines.
fn has_card(root: &Path) -> bool {
    const MADE_UP: [&str; 6] = ["virtio_gpu", "virtio-pci", "vmwgfx", "vgem", "vkms", "bochs-drm"];
    let is_real = |card: std::fs::DirEntry| {
        let driver = std::fs::read_link(card.path().join("device/driver")).unwrap_or_default();
        let driver = driver.file_name().unwrap_or_default().to_string_lossy();
        card.file_name().to_string_lossy().starts_with("renderD") && !driver.is_empty() && !MADE_UP.contains(&&*driver)
    };
    root.join("proc/driver/nvidia/version").exists()
        || std::fs::read_dir(root.join("sys/class/drm")).is_ok_and(|all| all.flatten().any(is_real))
}

#[test]
fn tells_real_cards_from_made_up_ones() {
    let root = std::env::temp_dir().join(format!("cast-cards-{}", std::process::id()));
    let add = |name: &str, driver: &str| {
        let device = root.join("sys/class/drm").join(name).join("device");
        std::fs::create_dir_all(&device).unwrap();
        std::os::unix::fs::symlink(Path::new("/sys/bus/pci/drivers").join(driver), device.join("driver")).unwrap();
    };
    assert!(!has_card(&root));
    add("renderD128", "virtio_gpu");
    add("card0", "amdgpu"); // Only shows pictures.
    assert!(!has_card(&root));
    add("renderD129", "amdgpu");
    assert!(has_card(&root));
    std::fs::remove_dir_all(root).unwrap();
}
