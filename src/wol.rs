use network_interface::{NetworkInterface, NetworkInterfaceConfig};
use std::collections::HashSet;
use std::io;
use std::net::UdpSocket;
use std::time::{Duration, Instant};

pub const WOL_PORT: u16 = 9;
const MAGIC_PACKET_LEN: usize = 102;
const WAKE_INTERVAL: Duration = Duration::from_secs(2);
const RETRY_DELAY: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Listening,
    PortBusy,
    Retrying,
    Received,
}

impl Event {
    pub fn label(self) -> &'static str {
        match self {
            Self::Listening => "待受中（UDP 9）",
            Self::PortBusy => "UDP 9 は使用中です（再試行中）",
            Self::Retrying => "待受エラー（再試行中）",
            Self::Received => "待受中（UDP 9）・WoL 受信済み",
        }
    }
}

pub fn listen(notify: impl FnMut(Event) -> bool) {
    serve(
        ("0.0.0.0", WOL_PORT),
        RETRY_DELAY,
        local_mac_addresses,
        notify,
    );
}

fn serve(
    address: (&str, u16),
    retry: Duration,
    addresses: impl Fn() -> HashSet<[u8; 6]>,
    mut notify: impl FnMut(Event) -> bool,
) {
    let mut last_error = None;
    let mut last_wake = None;
    loop {
        let result = UdpSocket::bind(address).and_then(|socket| {
            last_error = None;
            tracing::info!(port = address.1, "Wake-on-LANの待受を開始しました");
            if !notify(Event::Listening) {
                return Ok(());
            }
            // WSAEMSGSIZE on Windows would otherwise interrupt the receive loop.
            let mut buffer = vec![0; 65535];
            let mut cached = None;
            loop {
                let (length, source) = match socket.recv_from(&mut buffer) {
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    other => other?,
                };
                let Some(target) = magic_target(&buffer[..length]) else {
                    continue;
                };
                let now = Instant::now();
                if cached
                    .as_ref()
                    .is_none_or(|(t, _)| now.duration_since(*t) >= Duration::from_secs(1))
                {
                    cached = Some((now, addresses()));
                }
                if cached
                    .as_ref()
                    .is_some_and(|(_, macs)| macs.contains(&target))
                    && accept_wake(&mut last_wake, now)
                {
                    tracing::info!(%source,"このコンピュータ宛のマジックパケットを受信しました");
                    if !notify(Event::Received) {
                        return Ok(());
                    }
                }
            }
        });
        let Err(error) = result else { return };
        if last_error != Some(error.kind()) {
            tracing::warn!(%error,"WoLの待受を再試行します");
            last_error = Some(error.kind());
            let event = if error.kind() == io::ErrorKind::AddrInUse {
                Event::PortBusy
            } else {
                Event::Retrying
            };
            if !notify(event) {
                return;
            }
        }
        std::thread::sleep(retry);
    }
}

fn accept_wake(last: &mut Option<Instant>, now: Instant) -> bool {
    if last.is_some_and(|previous| now.duration_since(previous) < WAKE_INTERVAL) {
        return false;
    }
    *last = Some(now);
    true
}

fn magic_target(packet: &[u8]) -> Option<[u8; 6]> {
    if packet.len() < MAGIC_PACKET_LEN || packet[..6] != [0xff; 6] {
        return None;
    }
    let target: [u8; 6] = packet[6..12].try_into().ok()?;
    if !usable_address(&target) {
        return None;
    }
    packet[6..MAGIC_PACKET_LEN]
        .as_chunks::<6>()
        .0
        .iter()
        .all(|candidate| *candidate == target)
        .then_some(target)
}

fn local_mac_addresses() -> HashSet<[u8; 6]> {
    let addresses: HashSet<_> = NetworkInterface::show()
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "ネットワークインターフェースを取得できません");
            Vec::new()
        })
        .into_iter()
        .filter(|interface| !interface.internal)
        .filter_map(|interface| interface.mac_addr)
        .filter_map(|mac| parse_mac_address(&mac))
        .filter(usable_address)
        .collect();
    #[cfg(target_os = "macos")]
    {
        // getifaddrs can mask every hardware address with 02:00:00:00:00:00.
        // Keep usable live addresses as well as those listed for hardware ports.
        let mut addresses = addresses;
        match std::process::Command::new("/usr/sbin/networksetup")
            .arg("-listallhardwareports")
            .output()
        {
            Ok(output) if output.status.success() => {
                addresses.extend(hardware_addresses(&String::from_utf8_lossy(&output.stdout)));
            }
            _ => tracing::warn!("ハードウェアポートの一覧を取得できません"),
        }
        addresses
    }
    #[cfg(target_os = "windows")]
    addresses
}

fn usable_address(mac: &[u8; 6]) -> bool {
    *mac != [0; 6] && *mac != [2, 0, 0, 0, 0, 0] && mac[0] & 1 == 0
}

#[cfg(target_os = "macos")]
fn hardware_addresses(output: &str) -> impl Iterator<Item = [u8; 6]> + '_ {
    output
        .lines()
        .filter_map(|line| line.trim().strip_prefix("Ethernet Address: "))
        .filter_map(parse_mac_address)
        .filter(usable_address)
}

fn parse_mac_address(value: &str) -> Option<[u8; 6]> {
    let compact: String = value
        .chars()
        .filter(|character| character.is_ascii_hexdigit())
        .collect();
    if compact.len() != 12 {
        return None;
    }

    let mut result = [0_u8; 6];
    for (index, byte) in result.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&compact[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet_for(mac: [u8; 6]) -> Vec<u8> {
        let mut packet = vec![0xff; 6];
        for _ in 0..16 {
            packet.extend_from_slice(&mac);
        }
        packet
    }

    #[test]
    fn accepts_packet_for_local_mac() {
        let mac = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
        assert!(is_magic_packet(&packet_for(mac), &HashSet::from([mac])));
    }

    #[test]
    fn rejects_packet_for_another_machine() {
        let mine = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
        let other = [0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0xee];
        assert!(!is_magic_packet(&packet_for(other), &HashSet::from([mine])));
    }

    #[test]
    fn rejects_malformed_repetitions() {
        let mac = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
        let mut packet = packet_for(mac);
        packet[20] ^= 1;
        assert!(!is_magic_packet(&packet, &HashSet::from([mac])));
    }

    #[test]
    fn parses_common_mac_formats() {
        assert_eq!(
            parse_mac_address("02:11:22:33:44:55"),
            Some([2, 17, 34, 51, 68, 85])
        );
        assert_eq!(
            parse_mac_address("02-11-22-33-44-55"),
            Some([2, 17, 34, 51, 68, 85])
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn hardware_ports_ignore_masked_and_invalid_addresses() {
        let ports = "Device: en0\nEthernet Address: 02:00:00:00:00:00\n\
                     Device: en1\nEthernet Address: bc:11:22:33:44:55\n\
                     Ethernet Address: N/A\nEthernet Address: ff:ff:ff:ff:ff:ff";
        assert_eq!(
            hardware_addresses(ports).collect::<Vec<_>>(),
            [[188, 17, 34, 51, 68, 85]]
        );
        assert_eq!(magic_target(&packet_for([2, 0, 0, 0, 0, 0])), None);
    }

    fn is_magic_packet(packet: &[u8], local: &HashSet<[u8; 6]>) -> bool {
        magic_target(packet).is_some_and(|dest| local.contains(&dest))
    }

    #[test]
    fn rejects_truncation_but_allows_secureon_suffix() {
        let mut packet = packet_for([2, 3, 4, 5, 6, 7]);
        assert_eq!(magic_target(&packet[..101]), None);
        packet.extend([42; 6]);
        assert_eq!(magic_target(&packet), Some([2, 3, 4, 5, 6, 7]));
        packet[0] = 0;
        assert_eq!(magic_target(&packet), None);
        assert_eq!(magic_target(&packet_for([0; 6])), None);
        assert_eq!(magic_target(&packet_for([255; 6])), None);
    }

    #[test]
    fn burst_does_not_extend_the_cooldown() {
        let now = Instant::now();
        let mut last = None;
        assert!(accept_wake(&mut last, now));
        assert!(!accept_wake(&mut last, now + Duration::from_millis(1999)));
        assert!(accept_wake(&mut last, now + WAKE_INTERVAL));
    }

    #[test]
    fn recovers_from_port_conflict_and_filters_real_datagrams() {
        use std::sync::mpsc::channel;
        let occupied = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = occupied.local_addr().unwrap().port();
        let destination = ("127.0.0.1", port);
        let mine = [2, 3, 4, 5, 6, 7];
        let (tx, rx) = channel();
        let worker = std::thread::spawn(move || {
            serve(
                destination,
                Duration::from_millis(20),
                || HashSet::from([mine]),
                |event| tx.send(event).is_ok() && event != Event::Received,
            );
        });
        let next = || rx.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(next(), Event::PortBusy);
        drop(occupied);
        assert_eq!(next(), Event::Listening);
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        sender.send_to(&[0; 8192], destination).unwrap();
        sender
            .send_to(&packet_for([2, 3, 4, 5, 6, 8]), destination)
            .unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());
        sender.send_to(&packet_for(mine), destination).unwrap();
        assert_eq!(next(), Event::Received);
        worker.join().unwrap();
    }
}
