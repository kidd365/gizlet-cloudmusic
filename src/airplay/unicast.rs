use super::{AIRPLAY, MAX_RECORDS, RAOP, SERVICES};
use if_addrs::IfAddr;
use mdns_sd::{ServiceEvent, ServiceInfo};
use simple_dns::{rdata::RData, Name, Packet, PacketFlag, Question, CLASS, RCODE, TYPE};
use socket2::SockRef;
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

const GROUP: (Ipv4Addr, u16) = (Ipv4Addr::new(224, 0, 0, 251), 5353);

pub(super) struct Queries {
    sockets: Vec<UdpSocket>,
    id: u16,
    retry: Instant,
    interval: Duration,
    pending: Vec<String>,
    replies: Replies,
}

fn bind(ip: Ipv4Addr) -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind((ip, 0))?;
    socket.set_nonblocking(true)?;
    let _ = socket.set_multicast_ttl_v4(255);
    if !ip.is_unspecified() {
        SockRef::from(&socket).set_multicast_if_v4(&ip)?;
    }
    Ok(socket)
}

impl Queries {
    pub(super) fn start() -> Self {
        let mut sockets: Vec<_> = if_addrs::get_if_addrs()
            .unwrap_or_default()
            .into_iter()
            .filter(|intf| intf.is_oper_up() && !intf.is_loopback() && !intf.is_p2p())
            .filter_map(|intf| match intf.addr {
                IfAddr::V4(address) => bind(address.ip).ok(),
                _ => None,
            })
            .take(8)
            .collect();
        if sockets.is_empty() {
            sockets.extend(bind(Ipv4Addr::UNSPECIFIED));
        }
        let queries = Self {
            sockets,
            id: (getrandom::u32().unwrap_or_default() as u16).max(1),
            retry: Instant::now() + Duration::from_secs(1),
            interval: Duration::from_secs(1),
            pending: Vec::new(),
            replies: Replies::default(),
        };
        queries.browse();
        queries
    }

    pub(super) fn available(&self) -> bool {
        !self.sockets.is_empty()
    }

    fn send(&self, domain: &str, types: &[TYPE]) {
        let Ok(name) = Name::new(domain) else { return };
        let mut packet = Packet::new_query(self.id);
        for kind in types {
            packet.questions.push(Question::new(
                name.clone(),
                (*kind).into(),
                CLASS::IN.into(),
                false,
            ));
        }
        if let Ok(bytes) = packet.build_bytes_vec() {
            for socket in &self.sockets {
                let _ = socket.send_to(&bytes, GROUP);
            }
        }
    }

    fn browse(&self) {
        for service in SERVICES {
            self.send(service, &[TYPE::PTR]);
        }
        for name in &self.pending {
            self.send(name, &[TYPE::SRV, TYPE::TXT]);
        }
    }

    pub(super) fn poll(&mut self, events: &mut Vec<ServiceEvent>) {
        let mut buffer = [0; 9000];
        for socket in &self.sockets {
            for _ in 0..12 {
                let Ok((size, sender)) = socket.recv_from(&mut buffer) else {
                    break;
                };
                self.replies.parse(&buffer[..size], sender, self.id, events);
            }
        }
        for event in events.iter() {
            match event {
                ServiceEvent::ServiceFound(_, name)
                    if self.pending.len() < MAX_RECORDS
                        && !self
                            .pending
                            .iter()
                            .any(|entry| entry.eq_ignore_ascii_case(name)) =>
                {
                    self.pending.push(name.clone());
                    self.send(name, &[TYPE::SRV, TYPE::TXT]);
                }
                ServiceEvent::ServiceResolved(info) => {
                    self.pending
                        .retain(|entry| !entry.eq_ignore_ascii_case(info.get_fullname()));
                }
                ServiceEvent::ServiceRemoved(_, name) => {
                    self.pending
                        .retain(|entry| !entry.eq_ignore_ascii_case(name));
                }
                _ => {}
            }
        }
        if Instant::now() >= self.retry {
            self.browse();
            self.interval = (self.interval * 2).min(Duration::from_secs(4));
            self.retry = Instant::now() + self.interval;
        }
    }
}

fn service(name: &Name<'_>) -> Option<&'static str> {
    let mut labels = name.as_bytes();
    let instance = labels.next()?;
    let kind = labels.next()?;
    if instance.is_empty()
        || !labels.next()?.eq_ignore_ascii_case(b"_tcp")
        || !labels.next()?.eq_ignore_ascii_case(b"local")
        || labels.next().is_some()
    {
        return None;
    }
    if kind.eq_ignore_ascii_case(b"_raop") {
        Some(RAOP)
    } else if kind.eq_ignore_ascii_case(b"_airplay") {
        Some(AIRPLAY)
    } else {
        None
    }
}

#[derive(Default)]
struct Endpoint {
    target: Option<(String, IpAddr, u16)>,
    properties: HashMap<String, String>,
}

#[derive(Default)]
pub(super) struct Replies(HashMap<Name<'static>, Endpoint>);

impl Replies {
    pub(super) fn parse(
        &mut self,
        bytes: &[u8],
        sender: SocketAddr,
        id: u16,
        events: &mut Vec<ServiceEvent>,
    ) {
        let SocketAddr::V4(peer) = sender else { return };
        if peer.port() != GROUP.1 || !(peer.ip().is_private() || peer.ip().is_link_local()) {
            return;
        }
        let Ok(packet) = Packet::parse(bytes) else {
            return;
        };
        if !packet.has_flags(PacketFlag::RESPONSE)
            || packet.rcode() != RCODE::NoError
            || (packet.id() != id && packet.id() != 0)
        {
            return;
        }
        let records = || {
            packet
                .answers
                .iter()
                .chain(&packet.additional_records)
                .filter(|record| record.class == CLASS::IN)
                .take(128)
        };
        let mut changed = HashMap::new();
        for record in records() {
            if let RData::PTR(instance) = &record.rdata {
                let Some(kind) = service(instance) else {
                    continue;
                };
                if !record
                    .name
                    .to_string()
                    .eq_ignore_ascii_case(kind.trim_end_matches('.'))
                {
                    continue;
                }
                let name = format!("{}.", instance.0);
                if record.ttl == 0 {
                    self.0.remove(&instance.0.clone().into_owned());
                    events.push(ServiceEvent::ServiceRemoved(kind.into(), name));
                } else if !records()
                    .any(|rr| rr.name == instance.0 && matches!(rr.rdata, RData::SRV(_)))
                {
                    events.push(ServiceEvent::ServiceFound(kind.into(), name));
                }
                continue;
            }
            let Some(kind) = service(&record.name) else {
                continue;
            };
            if !matches!(record.rdata, RData::SRV(_) | RData::TXT(_)) {
                continue;
            }
            let name = record.name.clone().into_owned();
            if record.ttl == 0 {
                if matches!(record.rdata, RData::SRV(_)) {
                    self.0.remove(&name);
                    events.push(ServiceEvent::ServiceRemoved(
                        kind.into(),
                        format!("{}.", record.name),
                    ));
                }
                continue;
            }
            if self.0.len() >= MAX_RECORDS && !self.0.contains_key(&name) {
                continue;
            }
            let endpoint = self.0.entry(name.clone()).or_default();
            match &record.rdata {
                RData::SRV(srv) if srv.port != 0 && !srv.target.get_labels().is_empty() => {
                    let mut addresses = records()
                        .filter_map(|rr| match &rr.rdata {
                            RData::A(address) if rr.name == srv.target && rr.ttl > 0 => {
                                Some(Ipv4Addr::from(address.address))
                            }
                            _ => None,
                        })
                        .peekable();
                    let address = if addresses.peek().is_none() {
                        *peer.ip()
                    } else {
                        let Some(address) = addresses
                            .filter(|addr| addr.is_private() || addr.is_link_local())
                            .min_by_key(|addr| (addr != peer.ip(), addr.is_link_local(), *addr))
                        else {
                            continue;
                        };
                        address
                    };
                    endpoint.target =
                        Some((format!("{}.", srv.target), IpAddr::V4(address), srv.port));
                }
                RData::TXT(txt) => {
                    for (key, value) in txt.attributes() {
                        if matches!(key.as_str(), "cn" | "tp" | "et" | "pw") {
                            endpoint.properties.insert(key, value.unwrap_or_default());
                        }
                    }
                }
                _ => continue,
            }
            changed.insert(name, kind);
        }
        for (name, kind) in changed {
            let Some(endpoint) = self.0.get(&name) else {
                continue;
            };
            let Some((host, address, port)) = &endpoint.target else {
                continue;
            };
            let instance = mdns_sd::instance_name_unescaped(&name.to_string());
            if let Ok(info) = ServiceInfo::new(
                kind,
                &instance,
                host,
                *address,
                *port,
                endpoint.properties.clone(),
            ) {
                events.push(ServiceEvent::ServiceResolved(Box::new(
                    info.as_resolved_service(),
                )));
            }
        }
    }
}
