//! Android Auto Wireless Projection Protocol (WPP) over Bluetooth RFCOMM.
//!
//! Hands an Android phone the 5 GHz AP credentials (`WCP_SSID`, `WCP_PSK`, `wlan1` BSSID) and
//! TCP endpoint (`192.168.43.1:5277`) so it joins `wlan1` and opens a Wireless Android Auto
//! session to `aa-headless` (`livi_aa::server::run`).
//!
//! Wire format matches `livi-aa-proto/proto/wireless_setup.proto` and `livi-aa/src/wpp.rs`:
//!   [length: u16 BE][msg_id: u16 BE][protobuf payload]
use std::fs::File;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const AA_RFCOMM_CHANNEL: u8 = 2;
pub const AA_TCP_PORT: u16 = 5277;

// WirelessSetupMessageId (wireless_setup.proto)
const MSG_WIFI_START_REQUEST: u16 = 1;
const MSG_WIFI_INFO_REQUEST: u16 = 2;
const MSG_WIFI_INFO_RESPONSE: u16 = 3;
const MSG_WIFI_VERSION_REQUEST: u16 = 4;
const MSG_WIFI_VERSION_RESPONSE: u16 = 5;
const MSG_WIFI_CONNECT_STATUS: u16 = 6;
const MSG_WIFI_START_RESPONSE: u16 = 7;
const MSG_WIFI_PING_REQUEST: u16 = 8;
const MSG_WIFI_PING_RESPONSE: u16 = 9;

// WifiSecurityMode / WifiAccessPointType / WifiChannelType
const SECURITY_WPA2_PERSONAL: u64 = 8;
const AP_TYPE_STATIC: u64 = 0;
const CH_TYPE_5GHZ_ONLY: u64 = 0;
const CH_TYPE_24GHZ_ONLY: u64 = 1;

#[derive(Clone, Debug)]
pub struct WifiOffer {
    pub ssid: String,
    pub psk: String,
    pub bssid: String,
    pub ip: String,
    pub port: u16,
    pub channel: u8,
}

fn log(m: &str) {
    println!("[aa-wpp] {m}");
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(((v as u8) & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn pb_varint(out: &mut Vec<u8>, field: u32, v: u64) {
    put_varint(out, ((field as u64) << 3) | 0);
    put_varint(out, v);
}

fn pb_str(out: &mut Vec<u8>, field: u32, s: &str) {
    put_varint(out, ((field as u64) << 3) | 2);
    put_varint(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

fn frame(msg_id: u16, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&(body.len() as u16).to_be_bytes());
    out.extend_from_slice(&msg_id.to_be_bytes());
    out.extend_from_slice(body);
    out
}

fn channel_to_freq_mhz(ch: u8) -> u64 {
    if ch >= 36 {
        5000 + (ch as u64) * 5
    } else if ch == 14 {
        2484
    } else if ch >= 1 {
        2407 + (ch as u64) * 5
    } else {
        5180
    }
}

pub fn wifi_version_request(channel: u8) -> Vec<u8> {
    let mut pb = Vec::new();
    pb_varint(&mut pb, 1, 1); // major_version = 1
    pb_varint(&mut pb, 2, 0); // minor_version = 0
    let ch_type = if channel >= 36 { CH_TYPE_5GHZ_ONLY } else { CH_TYPE_24GHZ_ONLY };
    pb_varint(&mut pb, 3, ch_type);
    pb_varint(&mut pb, 4, channel_to_freq_mhz(channel));
    frame(MSG_WIFI_VERSION_REQUEST, &pb)
}

pub fn wifi_start_request(ip: &str, port: u16) -> Vec<u8> {
    let mut pb = Vec::new();
    pb_str(&mut pb, 1, ip);
    pb_varint(&mut pb, 2, port as u64);
    frame(MSG_WIFI_START_REQUEST, &pb)
}

pub fn wifi_info_response(offer: &WifiOffer) -> Vec<u8> {
    let mut pb = Vec::new();
    pb_str(&mut pb, 1, &offer.ssid);
    pb_str(&mut pb, 2, &offer.psk);
    pb_str(&mut pb, 3, &offer.bssid);
    pb_varint(&mut pb, 4, SECURITY_WPA2_PERSONAL);
    pb_varint(&mut pb, 5, AP_TYPE_STATIC);
    frame(MSG_WIFI_INFO_RESPONSE, &pb)
}

fn read_frame(r: &mut impl Read) -> std::io::Result<Option<(u16, Vec<u8>)>> {
    let mut hdr = [0u8; 4];
    match r.read_exact(&mut hdr) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u16::from_be_bytes([hdr[0], hdr[1]]) as usize;
    let id = u16::from_be_bytes([hdr[2], hdr[3]]);
    if len > 4096 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("oversized WPP frame ({len} bytes)"),
        ));
    }
    let mut body = vec![0u8; len];
    if len > 0 {
        r.read_exact(&mut body)?;
    }
    Ok(Some((id, body)))
}

/// Serve one Android phone on RFCOMM channel 2 until it disconnects.
pub fn serve(mut f: File, offer: &WifiOffer, carplay_active: &Arc<AtomicBool>) {
    if carplay_active.load(Ordering::Relaxed) {
        log("CarPlay session active; deferring wireless Android Auto handshake");
        return;
    }
    log(&format!(
        "Android phone connected on RFCOMM ch {AA_RFCOMM_CHANNEL}; offering AP {} ({}:{})",
        offer.ssid, offer.ip, offer.port
    ));
    // Initiate handshake: send StartRequest + VersionRequest so both older and newer Android Auto
    // clients immediately proceed to WifiInfoRequest.
    let start = wifi_start_request(&offer.ip, offer.port);
    if let Err(e) = f.write_all(&start) {
        log(&format!("write WifiStartRequest failed: {e}"));
        return;
    }
    let ver = wifi_version_request(offer.channel);
    if let Err(e) = f.write_all(&ver) {
        log(&format!("write WifiVersionRequest failed: {e}"));
        return;
    }

    loop {
        match read_frame(&mut f) {
            Ok(None) => {
                log("phone closed RFCOMM");
                return;
            }
            Ok(Some((MSG_WIFI_INFO_REQUEST, _))) => {
                log("<- WifiInfoRequest; sending AP credentials");
                let rsp = wifi_info_response(offer);
                if let Err(e) = f.write_all(&rsp) {
                    log(&format!("write WifiInfoResponse failed: {e}"));
                    return;
                }
            }
            Ok(Some((MSG_WIFI_VERSION_RESPONSE, _))) => {
                log("<- WifiVersionResponse; re-sending WifiStartRequest");
                let rsp = wifi_start_request(&offer.ip, offer.port);
                if let Err(e) = f.write_all(&rsp) {
                    log(&format!("write WifiStartRequest failed: {e}"));
                    return;
                }
            }
            Ok(Some((MSG_WIFI_START_RESPONSE, body))) => {
                log(&format!("<- WifiStartResponse ({} bytes)", body.len()));
            }
            Ok(Some((MSG_WIFI_CONNECT_STATUS, body))) => {
                log(&format!("<- WifiConnectStatus ({} bytes)", body.len()));
            }
            Ok(Some((MSG_WIFI_PING_REQUEST, body))) => {
                let rsp = frame(MSG_WIFI_PING_RESPONSE, &body);
                if let Err(e) = f.write_all(&rsp) {
                    log(&format!("write WifiPingResponse failed: {e}"));
                    return;
                }
            }
            Ok(Some((id, body))) => {
                log(&format!("<- WPP msg id={id} ({} bytes)", body.len()));
            }
            Err(e) => {
                log(&format!("RFCOMM read error: {e}"));
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_wifi_start_request() {
        let f = wifi_start_request("192.168.43.1", 5277);
        assert_eq!(u16::from_be_bytes([f[2], f[3]]), MSG_WIFI_START_REQUEST);
        let len = u16::from_be_bytes([f[0], f[1]]) as usize;
        assert_eq!(len, f.len() - 4);
        assert!(f[4..].windows(12).any(|w| w == b"192.168.43.1"));
    }

    #[test]
    fn encodes_wifi_info_response() {
        let offer = WifiOffer {
            ssid: "RCD330-TEST".into(),
            psk: "secret1234".into(),
            bssid: "aa:bb:cc:dd:ee:ff".into(),
            ip: "192.168.43.1".into(),
            port: 5277,
            channel: 36,
        };
        let f = wifi_info_response(&offer);
        assert_eq!(u16::from_be_bytes([f[2], f[3]]), MSG_WIFI_INFO_RESPONSE);
        let len = u16::from_be_bytes([f[0], f[1]]) as usize;
        assert_eq!(len, f.len() - 4);
        assert!(f[4..].windows(11).any(|w| w == b"RCD330-TEST"));
        assert!(f[4..].windows(10).any(|w| w == b"secret1234"));
        assert!(f[4..].windows(17).any(|w| w == b"aa:bb:cc:dd:ee:ff"));
    }

    #[test]
    fn encodes_wifi_version_request() {
        let f = wifi_version_request(36);
        assert_eq!(u16::from_be_bytes([f[2], f[3]]), MSG_WIFI_VERSION_REQUEST);
        assert_eq!(channel_to_freq_mhz(36), 5180);
        assert_eq!(channel_to_freq_mhz(6), 2437);
    }
}
