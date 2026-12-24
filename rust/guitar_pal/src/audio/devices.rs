//! Which microphone and output to use. On Android the default input follows routing, so a plugged-in headset
//! would take over without asking; the choice is made here instead.

/// The microphone used unless another is chosen, and while that one is not connected: the built-in one on Android,
/// the system's choice on desktop.
pub const BUILTIN: &str = "builtin";
/// The other microphones Android tells apart: the one at the back of the phone, USB, and a wired headset or jack
/// adapter (USB headsets count as `usb`). On desktop a microphone goes by its device name.
pub const ANDROID_MICS: [&str; 4] = [BUILTIN, "back", "usb", "headset"];

/// Android devices with their descriptions; empty when enumeration is unavailable.
#[cfg(target_os = "android")]
fn android_devices(host: &cpal::Host, input: bool) -> Vec<(cpal::Device, cpal::DeviceDescription)> {
    use cpal::traits::{DeviceTrait, HostTrait};
    if crate::platform::init_audio().is_err() {
        return Vec::new();
    }
    let devs = if input {
        host.input_devices().map(|d| d.collect::<Vec<_>>())
    } else {
        host.output_devices().map(|d| d.collect::<Vec<_>>())
    };
    devs.unwrap_or_default().into_iter().filter_map(|d| d.description().ok().map(|desc| (d, desc))).collect()
}

#[cfg(target_os = "android")]
fn is_headphones(desc: &cpal::DeviceDescription) -> bool {
    use cpal::{DeviceType, InterfaceType};
    matches!(desc.device_type(), DeviceType::Headphones | DeviceType::Headset | DeviceType::HearingAid)
        || desc.device_type() != DeviceType::Speaker
            && matches!(desc.interface_type(), InterfaceType::Bluetooth | InterfaceType::Usb | InterfaceType::Line)
}

/// The output side of a USB microphone (e.g. its monitor jack), which is not headphones.
#[cfg(target_os = "android")]
fn is_usb_mic_output(out: &cpal::DeviceDescription, inputs: &[(cpal::Device, cpal::DeviceDescription)]) -> bool {
    use cpal::{DeviceType, InterfaceType};
    out.interface_type() == InterfaceType::Usb
        && out.device_type() != DeviceType::Headset
        && inputs.iter().any(|(_, i)| i.interface_type() == InterfaceType::Usb && i.name() == out.name())
}

/// Bluetooth mics are skipped: Android only routes them in call mode (SCO), which also degrades the output.
#[cfg(target_os = "android")]
fn mic_source_of(desc: &cpal::DeviceDescription) -> Option<&'static str> {
    use cpal::{DeviceType, InterfaceType};
    if desc.interface_type() == InterfaceType::Bluetooth {
        None
    } else if desc.interface_type() == InterfaceType::Usb {
        Some("usb")
    } else if desc.device_type() == DeviceType::Headset {
        Some("headset")
    } else if desc.device_type() == DeviceType::Microphone {
        Some(if desc.address() == Some("back") { "back" } else { BUILTIN })
    } else {
        None
    }
}

/// The connected microphones to choose from.
#[cfg(target_os = "android")]
pub fn mic_sources() -> Vec<String> {
    let inputs = android_devices(&cpal::default_host(), true);
    let found: Vec<_> = inputs.iter().filter_map(|(_, d)| mic_source_of(d)).collect();
    ANDROID_MICS.into_iter().filter(|s| found.contains(s)).map(String::from).collect()
}

#[cfg(not(target_os = "android"))]
pub fn mic_sources() -> Vec<String> {
    use cpal::traits::HostTrait;
    let mut sources = vec![BUILTIN.to_string()];
    for name in cpal::default_host().input_devices().into_iter().flatten().filter_map(|d| device_name(&d)) {
        if !sources.contains(&name) {
            sources.push(name);
        }
    }
    sources
}

#[cfg(not(target_os = "android"))]
fn device_name(dev: &cpal::Device) -> Option<String> {
    use cpal::traits::DeviceTrait;
    dev.description().ok().map(|d| d.name().to_string())
}

/// The preferred `source` when it is connected, else the built-in mic; with the source it is.
#[cfg(target_os = "android")]
pub(crate) fn input_device(host: &cpal::Host, source: &str, _rate: u32) -> Option<(cpal::Device, String)> {
    use cpal::traits::HostTrait;
    let mut devs = android_devices(host, true);
    let find = |s| devs.iter().position(|(_, d)| mic_source_of(d) == Some(s));
    let found = find(source).map(|i| (i, source)).or_else(|| find(BUILTIN).map(|i| (i, BUILTIN)));
    found
        .map(|(i, s)| (devs.swap_remove(i).0, s.to_string()))
        .or_else(|| host.default_input_device().map(|d| (d, BUILTIN.into())))
}

/// The preferred `source` when it is connected, else the default input; unless they cannot record at `rate` (e.g.
/// a Bluetooth headset mic at 16 kHz on macOS), then the first input that can. With the source it is.
#[cfg(not(target_os = "android"))]
pub(crate) fn input_device(host: &cpal::Host, source: &str, rate: u32) -> Option<(cpal::Device, String)> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let takes_rate = |d: &cpal::Device| {
        d.supported_input_configs()
            .is_ok_and(|mut c| c.any(|r| (r.min_sample_rate()..=r.max_sample_rate()).contains(&rate)))
    };
    let named = |d: &cpal::Device| device_name(d).as_deref() == Some(source);
    if source != BUILTIN
        && let Some(dev) = host.input_devices().ok().and_then(|mut all| all.find(|d| named(d) && takes_rate(d)))
    {
        return Some((dev, source.to_string()));
    }
    host.default_input_device()
        .filter(takes_rate)
        .or_else(|| host.input_devices().ok().and_then(|mut all| all.find(takes_rate)))
        .or_else(|| host.default_input_device())
        .map(|d| (d, BUILTIN.into()))
}

/// Whether headphones (wired, USB, Bluetooth, hearing aid, line out) are connected. `None` when unknown:
/// on desktop, or when Android device enumeration is unavailable. A USB microphone's own output does not count.
#[cfg(target_os = "android")]
pub fn headphones_connected() -> Option<bool> {
    let host = cpal::default_host();
    let inputs = android_devices(&host, true);
    let outputs = android_devices(&host, false);
    if outputs.is_empty() {
        return None;
    }
    Some(outputs.iter().any(|(_, d)| is_headphones(d) && !is_usb_mic_output(d, &inputs)))
}

#[cfg(not(target_os = "android"))]
pub fn headphones_connected() -> Option<bool> {
    None
}

/// Bluetooth output adds 100 ms and more of latency: too late to play along, worth a warning.
#[cfg(target_os = "android")]
pub(crate) fn bluetooth_output(host: &cpal::Host) -> bool {
    android_devices(host, false).iter().any(|(_, d)| d.interface_type() == cpal::InterfaceType::Bluetooth)
}

#[cfg(not(target_os = "android"))]
pub(crate) fn bluetooth_output(_host: &cpal::Host) -> bool {
    false
}

/// A name for what the sound comes out of. Android's default device doesn't tell: there it is the headphones that
/// are connected, Bluetooth first as in Android's own routing.
#[cfg(target_os = "android")]
pub(crate) fn output_name(host: &cpal::Host, _out: &cpal::Device) -> String {
    let inputs = android_devices(host, true);
    let mut outputs = android_devices(host, false);
    outputs.retain(|(_, d)| is_headphones(d) && !is_usb_mic_output(d, &inputs));
    let bluetooth = outputs.iter().find(|(_, d)| d.interface_type() == cpal::InterfaceType::Bluetooth);
    bluetooth.or(outputs.first()).map_or_else(|| "Speaker".into(), |(_, d)| d.name().to_string())
}

#[cfg(not(target_os = "android"))]
pub(crate) fn output_name(_host: &cpal::Host, out: &cpal::Device) -> String {
    use cpal::traits::DeviceTrait;
    out.description().map_or_else(|_| "?".into(), |d| d.name().to_string())
}

/// `preferred` when the output device supports it, else the device's default rate (e.g. 44.1 kHz Bluetooth
/// headphones on macOS).
pub(crate) fn output_rate(dev: &cpal::Device, preferred: u32) -> u32 {
    use cpal::traits::DeviceTrait;
    let supported = dev
        .supported_output_configs()
        .is_ok_and(|mut c| c.any(|r| (r.min_sample_rate()..=r.max_sample_rate()).contains(&preferred)));
    if supported { preferred } else { dev.default_output_config().map_or(preferred, |c| c.sample_rate()) }
}
