use mdns_sd::{ResolvedService, ServiceDaemon, ServiceEvent};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

const RAOP: &str = "_raop._tcp.local.";
const AIRPLAY: &str = "_airplay._tcp.local.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    service: String,
    raop: bool,
    pub name: String,
    pub address: SocketAddr,
    pub supported: bool,
}

impl Device {
    fn resolve(info: &ResolvedService) -> Option<Self> {
        let raop = info.ty_domain.eq_ignore_ascii_case(RAOP);
        if info.get_port() == 0 || !(raop || info.ty_domain.eq_ignore_ascii_case(AIRPLAY)) {
            return None;
        }
        let ip = info
            .get_addresses_v4()
            .into_iter()
            .filter(|ip| ip.is_private() || ip.is_link_local())
            .min_by_key(|ip| (ip.is_link_local(), *ip))?;
        let service = info.get_fullname().to_owned();
        let instance = mdns_sd::instance_name_unescaped(&service);
        let label = instance
            .split_once('@')
            .filter(|(prefix, _)| {
                raop && prefix.len() == 12 && prefix.chars().all(|ch| ch.is_ascii_hexdigit())
            })
            .map_or(instance.as_str(), |(_, name)| name);
        let name: String = label
            .trim()
            .chars()
            .filter(|ch| !ch.is_control())
            .take(64)
            .collect();
        let allows = |key, expected| {
            info.get_property_val_str(key).is_none_or(|values| {
                values
                    .split(',')
                    .any(|value| value.trim().eq_ignore_ascii_case(expected))
            })
        };
        let password = info
            .get_property_val_str("pw")
            .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"));
        Some(Self {
            service,
            raop,
            name: if name.is_empty() {
                ip.to_string()
            } else {
                name
            },
            address: SocketAddr::new(ip.into(), info.get_port()),
            supported: !password && allows("et", "0") && allows("cn", "1") && allows("tp", "UDP"),
        })
    }
}

struct Browser {
    daemon: ServiceDaemon,
    streams: Vec<mdns_sd::Receiver<ServiceEvent>>,
    deadline: Instant,
}

impl Drop for Browser {
    fn drop(&mut self) {
        for service in [RAOP, AIRPLAY] {
            let _ = self.daemon.stop_browse(service);
        }
        let _ = self.daemon.shutdown();
    }
}

#[derive(Default)]
pub struct Discovery {
    browser: Option<Browser>,
    records: Vec<Device>,
    pub failed: bool,
}

impl Discovery {
    pub fn start() -> Self {
        let browser = ServiceDaemon::new().ok().and_then(|daemon| {
            let streams = [RAOP, AIRPLAY]
                .into_iter()
                .filter_map(|service| daemon.browse(service).ok())
                .collect();
            let browser = Browser {
                daemon,
                streams,
                deadline: Instant::now() + Duration::from_secs(7),
            };
            (!browser.streams.is_empty()).then_some(browser)
        });
        Self {
            failed: browser.is_none(),
            browser,
            records: Vec::new(),
        }
    }

    pub fn searching(&self) -> bool {
        self.browser.is_some()
    }

    pub fn devices(&self) -> impl Iterator<Item = &Device> {
        self.records.iter().filter(|record| {
            record.raop
                || !self
                    .records
                    .iter()
                    .any(|other| other.address.ip() == record.address.ip() && other.raop)
        })
    }

    fn update(&mut self, event: ServiceEvent) -> bool {
        match event {
            ServiceEvent::ServiceResolved(info) => {
                let Some(device) = Device::resolve(&info) else {
                    return false;
                };
                if let Some(old) = self.records.iter_mut().find(|old| {
                    old.service == device.service
                        || (old.raop == device.raop && old.address == device.address)
                }) {
                    if *old == device {
                        return false;
                    }
                    *old = device;
                } else if self.records.len() < 64 {
                    self.records.push(device);
                } else {
                    return false;
                }
                true
            }
            ServiceEvent::ServiceRemoved(_, service) => {
                let count = self.records.len();
                self.records.retain(|item| item.service != service);
                count != self.records.len()
            }
            _ => false,
        }
    }

    pub fn poll(&mut self) -> bool {
        let Some(browser) = &self.browser else {
            return false;
        };
        let finished = Instant::now() >= browser.deadline;
        let events: Vec<_> = browser
            .streams
            .iter()
            .flat_map(|stream| stream.try_iter().take(32))
            .collect();
        let mut changed = false;
        for event in events {
            changed |= self.update(event);
        }
        if finished {
            self.browser = None;
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdns_sd::ServiceInfo;

    fn found(
        service: &str,
        name: &str,
        address: &str,
        port: u16,
        attrs: &[(&str, &str)],
    ) -> ServiceEvent {
        let info = ServiceInfo::new(service, name, "speaker.local.", address, port, attrs).unwrap();
        ServiceEvent::ServiceResolved(Box::new(info.as_resolved_service()))
    }

    #[test]
    fn prefer_audio_advertisement_and_handle_removal() {
        let mut list = Discovery::default();
        assert!(list.update(found(AIRPLAY, "客厅", "192.168.1.2", 7000, &[])));
        let audio = || {
            found(
                RAOP,
                "010203AABBCC@客厅",
                "192.168.1.2",
                5000,
                &[("et", "0,1")],
            )
        };
        assert!(list.update(audio()));
        assert!(!list.update(audio()));
        assert_eq!(list.devices().count(), 1);
        let device = list.devices().next().unwrap();
        assert_eq!(device.name, "客厅");
        assert_eq!(device.address.port(), 5000);
        assert!(device.supported);
        let removed = ServiceEvent::ServiceRemoved(RAOP.into(), device.service.clone());
        assert!(list.update(removed));
        assert_eq!(list.devices().next().unwrap().address.port(), 7000);
    }

    #[test]
    fn restrict_targets_to_lan_and_flag_authentication() {
        let mut list = Discovery::default();
        assert!(!list.update(found(RAOP, "Public", "203.0.113.3", 5000, &[])));
        assert!(list.update(found(RAOP, "PIN", "10.0.0.2", 5000, &[("pw", "true")])));
        assert!(list.update(found(RAOP, "Protected", "10.0.0.3", 5000, &[("et", "3,5")])));
        assert!(list.devices().all(|device| !device.supported));
    }
}
