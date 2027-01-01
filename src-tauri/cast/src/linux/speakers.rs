//! Hears whatever the PC plays.

use gstreamer::prelude::*;
use gstreamer::{self as gst, MessageType, MessageView};
use gstreamer_app::AppSink;

use crate::signaling::{Error, Result};
use crate::sound::RATE;

pub struct Speakers {
    pipeline: gst::Pipeline,
    sink: AppSink,
}

impl Speakers {
    /// PipeWire has this too, and moves it along when the user picks other speakers.
    pub fn open() -> Result<Speakers> {
        gst::init()?;
        if gst::ElementFactory::find("pulsesrc").is_none() {
            let text = "This computer can't cast its sound yet, because a package is missing. The help page on GitHub, \
                        docs/casting-on-linux.md, lists them.";
            return Err(Error::Rejected(text.into()));
        }
        let pipeline = gst::parse::launch(&format!(
            "pulsesrc device=@DEFAULT_MONITOR@ client-name=\"Isaac Utils\" buffer-time=200000 latency-time=10000 \
             ! audioconvert ! audioresample ! audio/x-raw,format=F32LE,rate={RATE},channels=2,layout=interleaved \
             ! appsink name=sink sync=false"
        ))?;
        let pipeline = pipeline.downcast::<gst::Pipeline>().expect("more than one element");
        let sink = pipeline.by_name("sink").and_then(|s| s.downcast().ok()).expect("it has an appsink");
        let speakers = Speakers { pipeline, sink };
        speakers.pipeline.set_state(gst::State::Playing)?;
        Ok(speakers)
    }

    /// Adds what was played since the last time, as left and right samples. After an error they have to be opened again.
    pub fn read(&mut self, waiting: &mut Vec<f32>) -> Result<()> {
        while let Some(sample) = self.sink.try_pull_sample(gst::ClockTime::ZERO) {
            if let Some(data) = sample.buffer().and_then(|b| b.map_readable().ok()) {
                waiting.extend(data.as_chunks().0.iter().map(|&four| f32::from_le_bytes(four)));
            }
        }
        problem(&self.pipeline)
    }
}

impl Drop for Speakers {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

/// Returns what went wrong since the last time, if anything.
pub fn problem(pipeline: &gst::Pipeline) -> Result<()> {
    let message = pipeline.bus().and_then(|bus| bus.pop_filtered(&[MessageType::Error, MessageType::Eos]));
    match message.as_ref().map(|m| m.view()) {
        Some(MessageView::Error(e)) => Err(Error::Broken(format!("{} ({})", e.error(), e.debug().unwrap_or_default()))),
        Some(_) => Err(Error::Broken("it ended".into())),
        None => Ok(()),
    }
}
