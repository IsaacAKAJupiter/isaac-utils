//! Captures and encodes the screen for as long as it's wanted, with GStreamer.

use std::os::fd::IntoRawFd;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use gstreamer::prelude::*;
use gstreamer::{self as gst, PadProbeReturn, PadProbeType};
use gstreamer_app::AppSink;
use gstreamer_base::{BaseSrc, ffi::GstBaseSrcClass};

use crate::quality::Quality;
use crate::signaling::{Error, Result};

use super::Screens;
use super::encoder::{Controls, Encoder, find_encoder};
use super::portal::Share;
use super::speakers::problem;

/// Hands over the encoded screen, and when each picture was made since `begin`, while `go_on` says so. The user may take
/// their time to pick a screen, for as long as it's `casting`.
#[allow(clippy::too_many_arguments)] // The same as on Windows.
pub fn stream(
    screens: &Screens,
    _monitor: &str,
    quality: Quality,
    begin: Instant,
    mut on_video: impl FnMut(&[u8], Duration) + Send + 'static,
    on_start: impl FnOnce(Controls),
    casting: impl Fn() -> bool,
    go_on: impl Fn() -> bool,
) -> Result<()> {
    let encoder = find_encoder()?;
    screens.with_share(casting, |share| {
        let mut any = false;
        let show = || {
            let video = Video::open(share, encoder, quality)?;
            let offset = begin.elapsed().saturating_sub(video.now());
            on_start(encoder.controls(video.encoder.clone(), video.sink.clone()));
            let mut last = Instant::now();
            while go_on() && !screens.is_outdated() {
                if let Some(frame) = video.next(Duration::from_millis(50))? {
                    if !any {
                        eprintln!("cast: sending {} with {}: {}", quality, encoder.name, video.describe());
                    }
                    (any, last) = (true, Instant::now());
                    on_video(&frame.data, offset + frame.at);
                } else if last.elapsed() > Duration::from_secs(5) {
                    return Err(Error::Broken("the desktop sent no picture".into()));
                }
            }
            Ok(())
        };
        let result = show();
        (any, result)
    })
}

/// Something being encoded.
pub struct Video {
    pipeline: gst::Pipeline,
    encoder: gst::Element,
    sink: AppSink,
}

/// One encoded picture.
pub struct Frame {
    data: gst::buffer::MappedBuffer<gst::buffer::Readable>,
    /// When it came from the desktop, by the pipeline's clock.
    at: Duration,
}

impl Video {
    /// Starts encoding the shared screen.
    fn open(share: &Share, encoder: &Encoder, quality: Quality) -> Result<Self> {
        // Desktops only share a picture when something changes. Sending the last one again sharpens a still screen.
        // A picture that isn't encoded yet when the next one comes is dropped, so that it can't fall behind.
        let source = "pipewiresrc name=screen keepalive-time=250 ! queue leaky=downstream max-size-buffers=1";
        let video = Self::new(source, encoder)?;
        let screen = video.find("screen");
        screen.set_property("fd", share.pipewire()?.into_raw_fd()); // It closes it too.
        screen.set_property("path", share.node.to_string());
        video.limit_size(&screen, quality.long_side as i32);
        video.set_pace(&screen, quality.fps);
        video.set_rate(quality.fps as i32);
        encoder.controls(video.encoder.clone(), video.sink.clone()).set_bitrate(quality.max_bitrate())?;
        video.play()?;
        Ok(video)
    }

    /// Prepares to encode what `source` makes, which has an element named screen.
    pub fn new(source: &str, encoder: &Encoder) -> Result<Self> {
        let Encoder { element, convert, takes, options, .. } = encoder;
        let pipeline = gst::parse::launch(&format!(
            "{source} ! {convert} ! capsfilter name=size caps=\"{takes},pixel-aspect-ratio=1/1\" \
             ! {element} name=encoder {options} ! video/x-h264,profile=constrained-baseline \
             ! h264parse config-interval=-1 ! video/x-h264,stream-format=byte-stream,alignment=au \
             ! appsink name=sink sync=false max-buffers=4"
        ))?;
        let pipeline = pipeline.downcast::<gst::Pipeline>().expect("more than one element");
        let encoder = pipeline.by_name("encoder").expect("it has an encoder");
        let sink = pipeline.by_name("sink").and_then(|s| s.downcast().ok()).expect("it has an appsink");
        Ok(Self { pipeline, encoder, sink })
    }

    pub fn play(&self) -> Result<()> {
        self.pipeline.set_state(gst::State::Playing)?;
        Ok(())
    }

    fn find(&self, name: &str) -> gst::Element {
        self.pipeline.by_name(name).expect("the pipeline has it")
    }

    /// Sets the size to send once the size of the screen is known, and again if that changes. Until then, and with a
    /// scaled screen, the desktop may have said another one.
    fn limit_size(&self, screen: &gst::Element, limit: i32) {
        let filter = self.find("size");
        let pad = source_pad(screen);
        let next = pad.peer().expect("something takes it");
        pad.add_probe(PadProbeType::EVENT_DOWNSTREAM, move |pad, info| {
            let Some(gst::EventView::Caps(event)) = info.event().map(|e| e.view()) else { return PadProbeReturn::Ok };
            let caps = event.caps();
            // The desktop can take ordinary memory away while it's being read, which would crash. So copy that first.
            // Pictures on the graphics card stay until they're let go of.
            if let Some(screen) = pad.parent_element() {
                screen.set_property("always-copy", !is_on_card(caps));
            }
            let size = caps.structure(0).and_then(|s| Some((s.get("width").ok()?, s.get("height").ok()?)));
            let Some((width, height)) = size else { return PadProbeReturn::Ok };
            let (width, height) = fit(width, height, limit);
            let mut caps = filter.property::<gst::Caps>("caps");
            caps.make_mut().set("width", width);
            caps.make_mut().set("height", height);
            filter.set_property("caps", caps);
            PadProbeReturn::Ok
        });
        // Setting the size makes GStreamer agree on everything again with the desktop, which breaks the sharing on some.
        next.add_probe(PadProbeType::EVENT_UPSTREAM, |_, info| match info.event().map(|e| e.type_()) {
            Some(gst::EventType::Reconfigure) => PadProbeReturn::Drop,
            _ => PadProbeReturn::Ok,
        });
    }

    /// Screens have no fixed rate, and then encoders assume 30, which doubles the bitrate at 60.
    fn set_rate(&self, fps: i32) {
        let pad = self.encoder.static_pad("sink").expect("encoders take something");
        pad.add_probe(PadProbeType::EVENT_DOWNSTREAM, move |_, info| {
            if let Some(gst::EventView::Caps(event)) = info.event().map(|e| e.view()) {
                let mut caps = event.caps_owned();
                caps.make_mut().set("framerate", gst::Fraction::new(fps, 1));
                info.data = Some(gst::PadProbeData::Event(gst::event::Caps::new(&caps)));
            }
            PadProbeReturn::Ok
        });
    }

    /// Drops pictures that come faster than wanted. They may come a little early, as screens aren't that regular.
    fn set_pace(&self, screen: &gst::Element, fps: u32) {
        ignore_times(screen.downcast_ref().expect("it's a source"));
        let period = gst::ClockTime::SECOND / u64::from(fps);
        let next = Mutex::new(gst::ClockTime::ZERO);
        source_pad(screen).add_probe(PadProbeType::BUFFER, move |pad, info| {
            let now = pad.parent_element().and_then(|screen| screen.current_running_time());
            let (Some(now), Some(gst::PadProbeData::Buffer(buffer))) = (now, &mut info.data) else {
                return PadProbeReturn::Ok;
            };
            let mut next = next.lock().unwrap();
            if now + period / 2 < *next {
                return PadProbeReturn::Drop;
            }
            *next = now.max(*next) + period;
            let buffer = buffer.make_mut();
            buffer.set_pts(now);
            buffer.set_dts(None);
            PadProbeReturn::Ok
        });
    }

    /// Waits for an encoded picture, and returns nothing if none came in time.
    pub fn next(&self, wait: Duration) -> Result<Option<Frame>> {
        let until = Instant::now() + wait;
        loop {
            if let Some(sample) = self.sink.try_pull_sample(gst::ClockTime::from_mseconds(50)) {
                // NVIDIA's encoder moves the times, and says by how much in the segment.
                let segment = sample.segment().and_then(|s| s.downcast_ref::<gst::ClockTime>());
                let at = segment.and_then(|s| s.to_running_time(sample.buffer()?.pts()));
                let data = sample.buffer_owned().and_then(|b| b.into_mapped_buffer_readable().ok());
                let data = data.ok_or_else(|| Error::Broken("an unreadable picture".into()))?;
                return Ok(Some(Frame { data, at: at.map_or_else(|| self.now(), Into::into) }));
            }
            problem(&self.pipeline)?;
            if Instant::now() > until {
                return Ok(None);
            }
        }
    }

    fn now(&self) -> Duration {
        self.pipeline.current_running_time().map(Into::into).unwrap_or_default()
    }

    /// Tells how the picture gets to the encoder.
    fn describe(&self) -> String {
        let caps = source_pad(&self.find("screen")).current_caps();
        let how = if caps.is_some_and(|c| is_on_card(&c)) { "the graphics card" } else { "ordinary memory" };
        let gets = self.encoder.static_pad("sink").and_then(|pad| pad.current_caps());
        format!(
            "the screen comes through {how}, and the encoder gets {}",
            gets.map(|c| c.to_string()).unwrap_or_default()
        )
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

fn source_pad(element: &gst::Element) -> gst::Pad {
    element.static_pad("src").expect("sources give something")
}

fn is_on_card(caps: &gst::CapsRef) -> bool {
    caps.features(0).is_some_and(|f| f.contains("memory:DMABuf"))
}

/// The size to send. Encoders want even sizes.
fn fit(width: i32, height: i32, limit: i32) -> (i32, i32) {
    let longest = width.max(height);
    let scaled = |side: i32| if longest > limit { side * limit / longest } else { side } & !1;
    (scaled(width), scaled(height))
}

/// Desktops give their pictures a time that GStreamer misreads if the first one has none: it then waits for minutes before
/// it passes the next one on. So it isn't told about those times, and the time a picture came in is used.
fn ignore_times(screen: &BaseSrc) {
    unsafe extern "C" fn no_times(
        _: *mut gstreamer_base::ffi::GstBaseSrc,
        _: *mut gst::ffi::GstBuffer,
        start: *mut gst::ffi::GstClockTime,
        end: *mut gst::ffi::GstClockTime,
    ) {
        // SAFETY: GStreamer passes two places to write to.
        unsafe {
            *start = gst::ffi::GST_CLOCK_TIME_NONE;
            *end = gst::ffi::GST_CLOCK_TIME_NONE;
        }
    }
    // SAFETY: a BaseSrc's class starts with a GstBaseSrcClass. Only this app's own pipewiresrc elements share it, and they
    // all want this.
    unsafe {
        let class = (*screen.as_ptr().cast::<gst::glib::gobject_ffi::GTypeInstance>()).g_class;
        (*class.cast::<GstBaseSrcClass>()).get_times = Some(no_times);
    }
}

#[test]
fn sizes_fit() {
    assert_eq!(fit(1920, 1080, 1920), (1920, 1080));
    assert_eq!(fit(3840, 2160, 1920), (1920, 1080));
    assert_eq!(fit(1080, 1921, 1920), (1078, 1920));
    assert_eq!(fit(641, 481, 1920), (640, 480));
}
