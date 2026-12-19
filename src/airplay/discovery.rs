use mdns_sd::{ResolvedService, ServiceDaemon, ServiceEvent};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

#[path = "unicast.rs"]
mod unicast;

const RAOP: &str = "_raop._tcp.local.";
const AIRPLAY: &str = "_airplay._tcp.local.";
const SERVICES: [&str; 2] = [RAOP, AIRPLAY];
const SEARCH_TIME: Duration = Duration::from_secs(12);
const MAX_RECORDS: usize = 64;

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
    daemon: Option<ServiceDaemon>,
    streams: Vec<mdns_sd::Receiver<ServiceEvent>>,
    direct: unicast::Queries,
    deadline: Instant,
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(daemon) = &self.daemon {
            for service in SERVICES {
                let _ = daemon.stop_browse(service);
            }
            let _ = daemon.shutdown();
        }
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
        let daemon = ServiceDaemon::new().ok();
        let streams: Vec<_> = SERVICES
            .into_iter()
            .filter_map(|service| daemon.as_ref()?.browse(service).ok())
            .collect();
        let direct = unicast::Queries::start();
        let browser = (!streams.is_empty() || direct.available()).then_some(Browser {
            daemon,
            streams,
            direct,
            deadline: Instant::now() + SEARCH_TIME,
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
                    old.service.eq_ignore_ascii_case(&device.service)
                        || (old.raop == device.raop && old.address == device.address)
                }) {
                    if *old == device {
                        return false;
                    }
                    *old = device;
                } else if self.records.len() < MAX_RECORDS {
                    self.records.push(device);
                } else {
                    return false;
                }
                true
            }
            ServiceEvent::ServiceRemoved(_, service) => {
                let count = self.records.len();
                self.records
                    .retain(|item| !item.service.eq_ignore_ascii_case(&service));
                count != self.records.len()
            }
            _ => false,
        }
    }

    pub fn poll(&mut self) -> bool {
        let Some(browser) = &mut self.browser else {
            return false;
        };
        let finished = Instant::now() >= browser.deadline;
        let mut events: Vec<_> = browser
            .streams
            .iter()
            .flat_map(|stream| stream.try_iter().take(32))
            .collect();
        browser.direct.poll(&mut events);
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
    use simple_dns::rdata::{RData, PTR, SRV, TXT};
    use simple_dns::{Name, Packet, ResourceRecord, CLASS};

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

    const SPEAKER: &str = r"0123456789AB@书房\.一号._raop._tcp.local.";
    const SOURCE: &str = "192.168.10.20:5353";

    fn record(name: &'static str, data: RData<'static>) -> ResourceRecord<'static> {
        ResourceRecord::new(Name::new(name).unwrap(), CLASS::IN, 10, data)
    }

    fn endpoint() -> ResourceRecord<'static> {
        record(
            SPEAKER,
            RData::SRV(SRV {
                target: Name::new("speaker.local.").unwrap(),
                port: 7000,
                priority: 0,
                weight: 0,
            }),
        )
    }

    fn receive(cache: &mut unicast::Replies, reply: Packet<'_>) -> Vec<ServiceEvent> {
        let bytes = reply.build_bytes_vec_compressed().unwrap();
        let mut events = Vec::new();
        cache.parse(&bytes, SOURCE.parse().unwrap(), 42, &mut events);
        events
    }

    #[test]
    fn compressed_unicast_reply_is_selectable_once_alongside_multicast() {
        let mut reply = Packet::new_reply(42);
        reply
            .answers
            .push(record(RAOP, RData::PTR(PTR(Name::new(SPEAKER).unwrap()))));
        let mut attrs = TXT::new();
        for field in ["cn=0,1", "et=0,4", "tp=UDP", "pw=false"] {
            attrs.add_string(field).unwrap();
        }
        reply.additional_records.extend([
            record(SPEAKER, RData::TXT(attrs)),
            record(
                "speaker.local.",
                RData::A(std::net::Ipv4Addr::new(192, 168, 10, 22).into()),
            ),
            endpoint(),
        ]);
        let mut list = Discovery::default();
        let mut cache = unicast::Replies::default();
        list.update(found(AIRPLAY, "书房.一号", "192.168.10.22", 7000, &[]));
        for _ in 0..2 {
            for event in receive(&mut cache, reply.clone()) {
                list.update(event);
            }
        }
        assert_eq!(list.devices().count(), 1);
        let device = list.devices().next().unwrap();
        assert_eq!(device.name, "书房.一号");
        assert_eq!(device.address, "192.168.10.22:7000".parse().unwrap());
        assert!(device.raop && device.supported);
    }

    #[test]
    fn partial_replies_keep_auth_and_use_sender_when_address_is_missing() {
        let mut cache = unicast::Replies::default();
        let mut first = Packet::new_reply(42);
        first
            .answers
            .push(record(RAOP, RData::PTR(PTR(Name::new(SPEAKER).unwrap()))));
        first.additional_records.push(record(
            SPEAKER,
            RData::TXT(TXT::new().with_string("PW=TRUE").unwrap()),
        ));
        assert!(
            matches!(receive(&mut cache, first.clone()).as_slice(), [ServiceEvent::ServiceFound(_, name)] if name == SPEAKER)
        );
        let mut next = Packet::new_reply(42);
        next.answers.push(endpoint());
        let mut list = Discovery::default();
        for event in receive(&mut cache, next) {
            list.update(event);
        }
        let device = list.devices().next().unwrap();
        assert_eq!(device.address, "192.168.10.20:7000".parse().unwrap());
        assert!(!device.supported);
        first.answers[0].ttl = 0;
        first.additional_records.clear();
        for event in receive(&mut cache, first) {
            list.update(event);
        }
        assert_eq!(list.devices().count(), 0);
    }

    #[test]
    fn ignores_unrelated_packets_and_non_lan_endpoints() {
        let mut cache = unicast::Replies::default();
        let mut packet = Packet::new_reply(43);
        packet.answers.push(endpoint());
        assert!(receive(&mut cache, packet.clone()).is_empty());
        packet.set_id(42);
        let bytes = packet.build_bytes_vec().unwrap();
        let mut events = Vec::new();
        for source in ["192.168.10.20:53", "203.0.113.2:5353"] {
            cache.parse(&bytes, source.parse().unwrap(), 42, &mut events);
        }
        cache.parse(&bytes[..9], SOURCE.parse().unwrap(), 42, &mut events);
        assert!(events.is_empty());
        packet.additional_records.push(record(
            "speaker.local.",
            RData::A(std::net::Ipv4Addr::new(203, 0, 113, 9).into()),
        ));
        assert!(receive(&mut cache, packet).is_empty());
    }
}
