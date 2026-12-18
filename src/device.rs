use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

pub fn saving_power(mode: u8, battery: Option<rayui::platform::status::Battery>) -> bool {
    mode == 1
        || (mode == 2 && battery.is_some_and(|battery| battery.percent <= 20 && !battery.charging))
}

#[derive(Default)]
pub struct Monitor {
    usb: BTreeSet<String>,
    checked: Option<Instant>,
    status: Option<(bool, bool, bool)>,
    verbose: Option<bool>,
}

fn usb_cards(root: &Path) -> BTreeSet<String> {
    let mut cards = BTreeSet::new();
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name
                .strip_prefix("card")
                .is_some_and(|number| number.parse::<u32>().is_ok())
            {
                if let Ok(id) = fs::read_to_string(entry.path().join("usbid")) {
                    cards.insert(format!("{name}-{}", id.trim()));
                }
            }
        }
    }
    cards
}

fn params(raw: &str) -> Option<String> {
    let field = |key: &str| {
        raw.lines()
            .find_map(|line| line.strip_prefix(key))
            .and_then(|value| value.split_whitespace().next())
    };
    let rate = field("rate:")?.parse::<u32>().ok()?;
    let format = field("format:")?;
    let channels = field("channels:")?.parse::<u8>().ok()?;
    Some(format!("ALSA {rate} Hz · {format} · {channels} ch"))
}

fn actual_output() -> Option<String> {
    for descriptor in fs::read_dir("/proc/self/fd").ok()?.flatten() {
        let Ok(target) = fs::read_link(descriptor.path()) else {
            continue;
        };
        let Some(pcm) = target
            .to_str()
            .and_then(|name| name.strip_prefix("/dev/snd/pcmC"))
            .and_then(|name| name.strip_suffix('p'))
        else {
            continue;
        };
        let (card, device) = pcm.split_once('D')?;
        let path = format!(
            "/proc/asound/card{}/pcm{}p",
            card.parse::<u32>().ok()?,
            device.parse::<u32>().ok()?
        );
        for sub in fs::read_dir(path).ok()?.flatten() {
            let info = fs::read_to_string(sub.path().join("status")).unwrap_or_default();
            let owned = info.lines().any(|line| {
                line.strip_prefix("owner_pid").and_then(|text| {
                    text.trim_start_matches([' ', ':', '\t'])
                        .parse::<u32>()
                        .ok()
                }) == Some(std::process::id())
            });
            if owned {
                return params(&fs::read_to_string(sub.path().join("hw_params")).ok()?);
            }
        }
    }
    None
}

impl Monitor {
    pub fn poll(&mut self, output: &mut Option<String>, hidden: bool, focused: bool) -> bool {
        if self
            .checked
            .is_some_and(|last| last.elapsed() < Duration::from_millis(150))
        {
            return false;
        }
        self.checked = Some(Instant::now());
        let usb = usb_cards(Path::new("/proc/asound"));
        let removed = !self.usb.is_subset(&usb);
        let verbose = *self
            .verbose
            .get_or_insert_with(|| std::env::var_os("CLOUDWAVE_AUDIO_STATS").is_some());
        let status = (hidden, focused, rayui::media::other_audio_playing());
        let negotiated = actual_output();
        if verbose && (self.status != Some(status) || self.usb != usb || *output != negotiated) {
            eprintln!("CloudWave hidden={hidden} focused={focused} other_audio={} usb_cards={} output={negotiated:?}",status.2,usb.len());
        }
        self.status = Some(status);
        self.usb = usb;
        *output = negotiated;
        removed
    }

    pub fn log_command(&self, command: &rayui::media::Command) {
        if self.verbose == Some(true) {
            eprintln!("CloudWave media={command:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_power_saving_uses_charge_state_and_threshold() {
        use rayui::platform::status::Battery;
        assert!(saving_power(1, None));
        assert!(!saving_power(2, None));
        for (percent, charging, enabled) in
            [(21, false, false), (20, false, true), (10, true, false)]
        {
            assert_eq!(
                saving_power(2, Some(Battery { percent, charging })),
                enabled
            );
            assert!(!saving_power(0, Some(Battery { percent, charging })));
        }
    }
    #[test]
    fn output_is_reported_only_with_complete_parameters() {
        assert_eq!(params("closed"), None);
        for (rate, format) in [(44100, "S16_LE"), (48000, "S24_LE"), (96000, "S32_LE")] {
            let raw = format!("format: {format}\nchannels: 2\nrate: {rate} ({rate}/1)\n");
            assert_eq!(
                params(&raw),
                Some(format!("ALSA {rate} Hz · {format} · 2 ch"))
            );
        }
        let root = std::env::temp_dir().join(format!("cw-dac-{}", getrandom::u64().unwrap()));
        fs::create_dir_all(root.join("card1")).unwrap();
        fs::write(root.join("card1/usbid"), "test").unwrap();
        let before = usb_cards(&root);
        fs::remove_file(root.join("card1/usbid")).unwrap();
        assert!(!before.is_subset(&usb_cards(&root)));
        fs::remove_dir_all(root).unwrap();
    }
}
