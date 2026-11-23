use std::time::Duration;

use elitemic_dsp::{Processor, SAMPLE_RATE};
use elitemic_host::link::{Feed, Link};
use elitemic_host::settings::Settings;
use elitemic_host::{params_from_ladspa, PARAM_COUNT};
use ladspa::{DefaultValue, Plugin, PluginDescriptor, Port, PortConnection, PortDescriptor};

pub const LABEL: &str = "elitemic_mono";

/// How long a learned voice survives without any plugin instance (recording paused).
const REMEMBER_FOR: Duration = Duration::from_secs(20 * 60);

struct EliteMic {
    processor: Processor,
    unsupported_rate: bool,
    feed: Option<Feed>,
    bypass: bool,
    announced: bool,
}

fn control(name: &'static str, lower: f32, upper: f32, default: DefaultValue) -> Port {
    Port {
        name,
        desc: PortDescriptor::ControlInput,
        hint: None,
        default: Some(default),
        lower_bound: Some(lower),
        upper_bound: Some(upper),
    }
}

fn new_plugin(_: &PluginDescriptor, sample_rate: u64) -> Box<dyn Plugin + Send> {
    let mut processor = Processor::default();
    let bypass = Settings::load().bypass;
    processor.set_bypass(bypass);
    processor.reset();
    let feed = Link::open().ok().map(Feed::new);
    if let Some(speaker) = feed.as_ref().and_then(|f| f.remembered_speaker(REMEMBER_FOR)) {
        processor.remember_speaker(speaker);
    }
    Box::new(EliteMic {
        processor,
        unsupported_rate: sample_rate != SAMPLE_RATE as u64,
        feed,
        bypass,
        announced: false,
    })
}

impl Plugin for EliteMic {
    fn activate(&mut self) {
        // Sound servers deactivate and reactivate filters on suspend and stream moves; the
        // person in the headset has not changed, so the learned voice is kept.
        self.processor.restart();
        if let Some(feed) = &self.feed {
            feed.activated();
        }
    }

    fn run<'a>(&mut self, sample_count: usize, ports: &[&'a PortConnection<'a>]) {
        let input = &ports[0].unwrap_audio()[..sample_count];
        let mut output = ports[1].unwrap_audio_mut();
        let output = &mut output[..sample_count];
        if self.unsupported_rate {
            output.copy_from_slice(input);
            return;
        }
        let controls = params_from_ladspa(std::array::from_fn::<f32, PARAM_COUNT, _>(|i| *ports[2 + i].unwrap_control()));
        match self.feed.as_mut() {
            None => self.processor.set_params(controls),
            Some(feed) if !self.announced => {
                self.processor.set_params(controls);
                feed.announce(&controls, self.bypass);
                self.announced = true;
            }
            Some(feed) => {
                let commands = feed.poll();
                if let Some(params) = commands.params {
                    self.processor.set_params(params);
                }
                if let Some(bypass) = commands.bypass {
                    self.bypass = bypass;
                    self.processor.set_bypass(bypass);
                }
                if commands.reset {
                    self.processor.forget_speaker();
                }
            }
        }
        let (feed, bypass) = (&self.feed, self.bypass);
        self.processor.process_with(input, output, |info| {
            if let Some(feed) = feed {
                feed.publish(info, bypass);
            }
        });
    }
}

#[no_mangle]
#[allow(improper_ctypes_definitions)]
pub extern "C" fn get_ladspa_descriptor(index: u64) -> Option<PluginDescriptor> {
    (index == 0).then(|| PluginDescriptor {
        unique_id: 4_541_517,
        label: LABEL,
        properties: ladspa::PROP_INPLACE_BROKEN,
        name: "EliteMic near-speaker filter (mono)",
        maker: "EliteMic",
        copyright: "None",
        ports: vec![
            Port { name: "Input", desc: PortDescriptor::AudioInput, ..Default::default() },
            Port { name: "Output", desc: PortDescriptor::AudioOutput, ..Default::default() },
            control("VAD Threshold (%)", 0.0, 100.0, DefaultValue::Middle),
            control("Gate Floor (dBFS)", -90.0, 0.0, DefaultValue::Middle),
            control("Near Margin (dB)", 0.0, 48.0, DefaultValue::Low),
            control("Hold (ms)", 0.0, 800.0, DefaultValue::Low),
            control("Attenuation (dB)", 0.0, 80.0, DefaultValue::High),
            control("Recovery (dB/s)", 0.0, 0.8, DefaultValue::Low),
        ],
        new: new_plugin,
    })
}
