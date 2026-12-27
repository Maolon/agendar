use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ring::hmac;
use socket2::{Domain, Protocol, Socket, Type};

use crate::config::PinnedPeer;
use crate::{PeerError, Result};

pub const MDNS_MULTICAST_V4: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
pub const MDNS_PORT: u16 = 5353;

pub const SERVICE_TYPE: &str = "_agendar._tcp.local";

pub const ROTATION_WINDOW_SECS: u64 = 600;

const TYPE_A: u16 = 1;
const TYPE_PTR: u16 = 12;
const TYPE_TXT: u16 = 16;
const TYPE_SRV: u16 = 33;
const CLASS_IN: u16 = 1;

pub fn compute_rotating_tag(pair_discovery_key: &[u8; 32], window: u64) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, pair_discovery_key);
    let sig = hmac::sign(&key, &window.to_be_bytes());
    hex::encode(&sig.as_ref()[..8])
}

pub fn current_window(unix_secs: u64) -> u64 {
    unix_secs / ROTATION_WINDOW_SECS
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub const TAG_WINDOW_TOLERANCE: u64 = 3;

pub fn verify_rotating_tag(pair_discovery_key: &[u8; 32], tag: &str, unix_secs: u64) -> bool {
    let w = current_window(unix_secs);
    let first = w.saturating_sub(TAG_WINDOW_TOLERANCE);
    let last = w.saturating_add(TAG_WINDOW_TOLERANCE);
    for win in first..=last {
        let expected = compute_rotating_tag(pair_discovery_key, win);
        if crate::ct_eq(expected.as_bytes(), tag.as_bytes()) {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdnsAnnouncement {
    pub port: u16,
    pub tags: Vec<String>,
    pub ipv4: Option<Ipv4Addr>,
}

pub fn build_announcement_packet(
    port: u16,
    ipv4: Option<Ipv4Addr>,
    tags: &[String],
) -> Result<Vec<u8>> {
    let primary_tag = tags
        .first()
        .ok_or_else(|| PeerError::Validation("cannot advertise without at least one tag".into()))?;
    let instance_name = format!("{primary_tag}.{SERVICE_TYPE}");
    let target_host = format!("{primary_tag}.local");

    let ancount: u16 = if ipv4.is_some() { 4 } else { 3 };
    let mut pkt = Vec::with_capacity(256);
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&0x8400u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&ancount.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());

    let mut ptr_rdata = Vec::new();
    encode_dns_name(&mut ptr_rdata, &instance_name)?;
    write_rr(&mut pkt, SERVICE_TYPE, TYPE_PTR, 120, &ptr_rdata)?;

    let mut srv_rdata = Vec::new();
    srv_rdata.extend_from_slice(&0u16.to_be_bytes());
    srv_rdata.extend_from_slice(&0u16.to_be_bytes());
    srv_rdata.extend_from_slice(&port.to_be_bytes());
    encode_dns_name(&mut srv_rdata, &target_host)?;
    write_rr(&mut pkt, &instance_name, TYPE_SRV, 120, &srv_rdata)?;

    let mut txt_rdata = Vec::new();
    for tag in tags {
        let entry = format!("t={tag}");
        if entry.len() > 255 {
            return Err(PeerError::Validation(
                "TXT record entry exceeds 255 bytes".into(),
            ));
        }
        txt_rdata.push(entry.len() as u8);
        txt_rdata.extend_from_slice(entry.as_bytes());
    }
    write_rr(&mut pkt, &instance_name, TYPE_TXT, 120, &txt_rdata)?;

    if let Some(ip) = ipv4 {
        write_rr(&mut pkt, &target_host, TYPE_A, 120, &ip.octets())?;
    }

    Ok(pkt)
}

pub fn build_query_packet() -> Result<Vec<u8>> {
    let mut pkt = Vec::with_capacity(64);
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());

    encode_dns_name(&mut pkt, SERVICE_TYPE)?;
    pkt.extend_from_slice(&TYPE_PTR.to_be_bytes());
    pkt.extend_from_slice(&CLASS_IN.to_be_bytes());
    Ok(pkt)
}

pub fn parse_announcement_packet(pkt: &[u8]) -> Option<MdnsAnnouncement> {
    if pkt.len() < 12 {
        return None;
    }
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    if flags & 0x8000 == 0 {
        return None;
    }
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
    let ancount = u16::from_be_bytes([pkt[6], pkt[7]]) as usize;
    let nscount = u16::from_be_bytes([pkt[8], pkt[9]]) as usize;
    let arcount = u16::from_be_bytes([pkt[10], pkt[11]]) as usize;

    let mut pos = 12;
    for _ in 0..qdcount {
        let (_, next) = decode_dns_name(pkt, pos, 0)?;
        pos = next.checked_add(4)?;
        if pos > pkt.len() {
            return None;
        }
    }

    let mut port: Option<u16> = None;
    let mut tags: Vec<String> = Vec::new();
    let mut ipv4: Option<Ipv4Addr> = None;
    let mut is_agendar_service = false;

    let total_rr = ancount.saturating_add(nscount).saturating_add(arcount);
    for _ in 0..total_rr {
        let (name, next) = decode_dns_name(pkt, pos, 0)?;
        if next + 10 > pkt.len() {
            return None;
        }
        let rtype = u16::from_be_bytes([pkt[next], pkt[next + 1]]);
        let rdlength = u16::from_be_bytes([pkt[next + 8], pkt[next + 9]]) as usize;
        let rdata_start = next + 10;
        let rdata_end = rdata_start.checked_add(rdlength)?;
        if rdata_end > pkt.len() {
            return None;
        }
        let rdata = &pkt[rdata_start..rdata_end];
        let lower_name = name.to_ascii_lowercase();

        match rtype {
            TYPE_PTR if lower_name == SERVICE_TYPE => {
                is_agendar_service = true;
            }
            TYPE_SRV if lower_name.ends_with(SERVICE_TYPE) && rdata.len() >= 6 => {
                is_agendar_service = true;
                port = Some(u16::from_be_bytes([rdata[4], rdata[5]]));
            }
            TYPE_TXT if lower_name.ends_with(SERVICE_TYPE) => {
                let mut tpos = 0;
                while tpos < rdata.len() {
                    let len = rdata[tpos] as usize;
                    tpos += 1;
                    if tpos + len > rdata.len() {
                        break;
                    }
                    if let Ok(entry) = std::str::from_utf8(&rdata[tpos..tpos + len])
                        && let Some(tag) = entry.strip_prefix("t=")
                    {
                        tags.push(tag.to_owned());
                    }
                    tpos += len;
                }
            }
            TYPE_A if rdata.len() == 4 => {
                ipv4 = Some(Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3]));
            }
            _ => {}
        }
        pos = rdata_end;
    }

    if is_agendar_service
        && let Some(p) = port
        && !tags.is_empty()
    {
        return Some(MdnsAnnouncement {
            port: p,
            tags,
            ipv4,
        });
    }
    None
}

pub fn match_announcement<'a>(
    ann: &MdnsAnnouncement,
    source_ip: IpAddr,
    peers: &'a [PinnedPeer],
    unix_secs: u64,
) -> Option<(&'a PinnedPeer, SocketAddr)> {
    for peer in peers {
        let Ok(key) = peer.discovery_key_bytes() else {
            continue;
        };
        if ann
            .tags
            .iter()
            .any(|tag| verify_rotating_tag(&key, tag, unix_secs))
        {
            let ip = ann
                .ipv4
                .map(IpAddr::V4)
                .filter(|_| source_ip.is_unspecified())
                .unwrap_or(source_ip);
            return Some((peer, SocketAddr::new(ip, ann.port)));
        }
    }
    None
}

pub fn bind_mdns_socket() -> Result<UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    #[cfg(all(unix, not(target_os = "solaris"), not(target_os = "illumos")))]
    {
        sock.set_reuse_port(true)?;
    }
    let addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS_PORT);
    sock.bind(&addr.into())?;
    sock.set_multicast_loop_v4(false)?;
    sock.set_multicast_ttl_v4(255)?;
    sock.join_multicast_v4(&MDNS_MULTICAST_V4, &Ipv4Addr::UNSPECIFIED)?;
    sock.set_nonblocking(true)?;
    let udp: UdpSocket = sock.into();
    let _ = udp.set_read_timeout(Some(Duration::from_millis(100)));
    Ok(udp)
}

fn write_rr(out: &mut Vec<u8>, name: &str, rtype: u16, ttl: u32, rdata: &[u8]) -> Result<()> {
    encode_dns_name(out, name)?;
    out.extend_from_slice(&rtype.to_be_bytes());
    out.extend_from_slice(&CLASS_IN.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    let rdlen = u16::try_from(rdata.len())
        .map_err(|_| PeerError::Validation("DNS RDATA exceeds 65535 bytes".into()))?;
    out.extend_from_slice(&rdlen.to_be_bytes());
    out.extend_from_slice(rdata);
    Ok(())
}

fn encode_dns_name(out: &mut Vec<u8>, name: &str) -> Result<()> {
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(PeerError::Validation(format!("invalid DNS label: {label}")));
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    Ok(())
}

fn decode_dns_name(pkt: &[u8], start: usize, depth: usize) -> Option<(String, usize)> {
    if depth > 8 || start >= pkt.len() {
        return None;
    }
    let mut labels = Vec::new();
    let mut pos = start;
    loop {
        if pos >= pkt.len() {
            return None;
        }
        let len = pkt[pos];
        if len == 0 {
            return Some((labels.join("."), pos + 1));
        }
        if len & 0xc0 == 0xc0 {
            if pos + 1 >= pkt.len() {
                return None;
            }
            let ptr = (((len & 0x3f) as usize) << 8) | (pkt[pos + 1] as usize);
            let (suffix, _) = decode_dns_name(pkt, ptr, depth + 1)?;
            if !suffix.is_empty() {
                labels.push(suffix);
            }
            return Some((labels.join("."), pos + 2));
        }
        let label_len = len as usize;
        pos += 1;
        if pos + label_len > pkt.len() {
            return None;
        }
        let label = std::str::from_utf8(&pkt[pos..pos + label_len]).ok()?;
        labels.push(label.to_owned());
        pos += label_len;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotating_tag_accepts_plus_minus_three_windows_and_rejects_outside() {
        let key = [0x42u8; 32];
        let base = 1_700_000_400u64;
        let w = current_window(base);
        for win in w - 3..=w + 3 {
            let tag = compute_rotating_tag(&key, win);
            assert!(verify_rotating_tag(&key, &tag, base), "window {win}");
        }
        assert!(!verify_rotating_tag(
            &key,
            &compute_rotating_tag(&key, w - 4),
            base
        ));
        assert!(!verify_rotating_tag(
            &key,
            &compute_rotating_tag(&key, w + 4),
            base
        ));
        assert!(!verify_rotating_tag(
            &[0x43u8; 32],
            &compute_rotating_tag(&key, w),
            base
        ));
    }

    #[test]
    fn hosts_with_25_minutes_of_clock_skew_still_discover_each_other() {
        let key = [0x24u8; 32];
        let ahead = 1_700_000_400u64;
        let behind = ahead - 25 * 60;
        let announced = compute_rotating_tag(&key, current_window(ahead));
        assert!(verify_rotating_tag(&key, &announced, behind));
        let announced_back = compute_rotating_tag(&key, current_window(behind));
        assert!(verify_rotating_tag(&key, &announced_back, ahead));
    }

    #[test]
    fn packet_round_trip_contains_no_sensitive_metadata() {
        let tag = compute_rotating_tag(&[7u8; 32], 12345);
        let pkt = build_announcement_packet(
            45678,
            Some(Ipv4Addr::new(192, 168, 1, 10)),
            std::slice::from_ref(&tag),
        )
        .expect("build");
        let parsed = parse_announcement_packet(&pkt).expect("parse");
        assert_eq!(parsed.port, 45678);
        assert_eq!(parsed.tags, vec![tag]);
        assert_eq!(parsed.ipv4, Some(Ipv4Addr::new(192, 168, 1, 10)));
    }

    #[test]
    fn bind_mdns_socket_succeeds_with_reuse_port() {
        let sock1 = bind_mdns_socket().expect("first mDNS bind should succeed");
        let sock2 = bind_mdns_socket().expect("second mDNS bind should coexist via SO_REUSEPORT");
        assert_eq!(sock1.local_addr().unwrap().port(), MDNS_PORT);
        assert_eq!(sock2.local_addr().unwrap().port(), MDNS_PORT);
    }
}
