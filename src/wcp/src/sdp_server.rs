//! Minimal, `bluetoothd`-less SDP server advertising both:
//!   - Handle 0x00010000: "Wireless iAPv2" (UUID `00000000-deca-fade-deca-deafdecacaff`, RFCOMM ch 1)
//!   - Handle 0x00010001: "Android Auto"   (UUID `4de17a00-52cb-11e6-bdf4-0800200c9a66`, RFCOMM ch 2)
//!
//! Based on `carplayd`'s `sdp_server.rs` (public domain), extended with a second service record
//! for Wireless Android Auto so iPhones and Android phones both discover their RFCOMM channels
//! over L2CAP PSM 0x0001.

use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::sync::atomic::{AtomicBool, Ordering};

const AF_BLUETOOTH: libc::sa_family_t = 31;
const BTPROTO_L2CAP: libc::c_int = 0;
const SDP_PSM: u16 = 0x0001;

#[repr(C)]
#[derive(Clone, Copy)]
struct SockaddrL2 {
    l2_family: libc::sa_family_t,
    l2_psm: u16,
    l2_bdaddr: [u8; 6],
    l2_cid: u16,
    l2_bdaddr_type: u8,
}

const SDP_ERROR_RSP: u8 = 0x01;
const SDP_SVC_SEARCH_REQ: u8 = 0x02;
const SDP_SVC_SEARCH_RSP: u8 = 0x03;
const SDP_SVC_ATTR_REQ: u8 = 0x04;
const SDP_SVC_ATTR_RSP: u8 = 0x05;
const SDP_SVC_SEARCH_ATTR_REQ: u8 = 0x06;
const SDP_SVC_SEARCH_ATTR_RSP: u8 = 0x07;

const SDP_E_INVALID_HANDLE: u16 = 0x0002;
const SDP_E_INVALID_SYNTAX: u16 = 0x0003;
const SDP_E_INVALID_PDU_SIZE: u16 = 0x0004;
const SDP_E_INVALID_CONTINUE: u16 = 0x0005;

const IAP2_HANDLE: u32 = 0x0001_0000;
const AA_HANDLE: u32 = 0x0001_0001;

const IAP2_UUID: [u8; 16] = [
    0x00, 0x00, 0x00, 0x00, 0xde, 0xca, 0xfa, 0xde,
    0xde, 0xca, 0xde, 0xaf, 0xde, 0xca, 0xca, 0xff,
];
const AA_UUID: [u8; 16] = [
    0x4d, 0xe1, 0x7a, 0x00, 0x52, 0xcb, 0x11, 0xe6,
    0xbd, 0xf4, 0x08, 0x00, 0x20, 0x0c, 0x9a, 0x66,
];

#[rustfmt::skip]
const IAP2_RECORD_TEMPLATE: [u8; 89] = [
    0x35, 0x57,
    // ServiceRecordHandle = 0x00010000
    0x09, 0x00, 0x00,  0x0a, 0x00, 0x01, 0x00, 0x00,
    // ServiceClassIDList: UUID128 00000000-deca-fade-deca-deafdecacaff
    0x09, 0x00, 0x01,  0x35, 0x11, 0x1c,
        0x00, 0x00, 0x00, 0x00, 0xde, 0xca, 0xfa, 0xde,
        0xde, 0xca, 0xde, 0xaf, 0xde, 0xca, 0xca, 0xff,
    // ProtocolDescriptorList: L2CAP -> RFCOMM channel (patched at RFCOMM_CHAN_IDX)
    0x09, 0x00, 0x04,  0x35, 0x0c,
        0x35, 0x03, 0x19, 0x01, 0x00,
        0x35, 0x05, 0x19, 0x00, 0x03, 0x08, 0x01,
    // BrowseGroupList = PublicBrowseGroup (0x1002)
    0x09, 0x00, 0x05,  0x35, 0x03, 0x19, 0x10, 0x02,
    // BluetoothProfileDescriptorList = SerialPort (0x1101) v1.0
    0x09, 0x00, 0x09,  0x35, 0x08, 0x35, 0x06, 0x19, 0x11, 0x01, 0x09, 0x01, 0x00,
    // ServiceName (0x0100) = "Wireless iAPv2"
    0x09, 0x01, 0x00,  0x25, 0x0e,
        0x57, 0x69, 0x72, 0x65, 0x6c, 0x65, 0x73, 0x73, 0x20,
        0x69, 0x41, 0x50, 0x76, 0x32,
];

#[rustfmt::skip]
const AA_RECORD_TEMPLATE: [u8; 87] = [
    0x35, 0x55,
    // ServiceRecordHandle = 0x00010001
    0x09, 0x00, 0x00,  0x0a, 0x00, 0x01, 0x00, 0x01,
    // ServiceClassIDList: UUID128 4de17a00-52cb-11e6-bdf4-0800200c9a66
    0x09, 0x00, 0x01,  0x35, 0x11, 0x1c,
        0x4d, 0xe1, 0x7a, 0x00, 0x52, 0xcb, 0x11, 0xe6,
        0xbd, 0xf4, 0x08, 0x00, 0x20, 0x0c, 0x9a, 0x66,
    // ProtocolDescriptorList: L2CAP -> RFCOMM channel (patched at RFCOMM_CHAN_IDX)
    0x09, 0x00, 0x04,  0x35, 0x0c,
        0x35, 0x03, 0x19, 0x01, 0x00,
        0x35, 0x05, 0x19, 0x00, 0x03, 0x08, 0x02,
    // BrowseGroupList = PublicBrowseGroup (0x1002)
    0x09, 0x00, 0x05,  0x35, 0x03, 0x19, 0x10, 0x02,
    // BluetoothProfileDescriptorList = SerialPort (0x1101) v1.0
    0x09, 0x00, 0x09,  0x35, 0x08, 0x35, 0x06, 0x19, 0x11, 0x01, 0x09, 0x01, 0x00,
    // ServiceName (0x0100) = "Android Auto"
    0x09, 0x01, 0x00,  0x25, 0x0c,
        0x41, 0x6e, 0x64, 0x72, 0x6f, 0x69, 0x64, 0x20,
        0x41, 0x75, 0x74, 0x6f,
];

const RFCOMM_CHAN_IDX: usize = 48;

fn log(m: &str) {
    println!("[sdp] {m}");
}

struct Records {
    iap2: Vec<u8>,
    aa: Vec<u8>,
    ssa_iap2: Vec<u8>,
    ssa_aa: Vec<u8>,
    ssa_both: Vec<u8>,
}

fn wrap_seq(items: &[&[u8]]) -> Vec<u8> {
    let total: usize = items.iter().map(|x| x.len()).sum();
    let mut out = Vec::with_capacity(3 + total);
    if total <= 255 {
        out.push(0x35);
        out.push(total as u8);
    } else {
        out.push(0x36);
        out.extend_from_slice(&(total as u16).to_be_bytes());
    }
    for x in items {
        out.extend_from_slice(x);
    }
    out
}

fn build_records(iap2_chan: u8, aa_chan: u8) -> Records {
    let mut iap2 = IAP2_RECORD_TEMPLATE.to_vec();
    iap2[RFCOMM_CHAN_IDX] = iap2_chan;
    let mut aa = AA_RECORD_TEMPLATE.to_vec();
    aa[RFCOMM_CHAN_IDX] = aa_chan;
    let ssa_iap2 = wrap_seq(&[&iap2]);
    let ssa_aa = wrap_seq(&[&aa]);
    let ssa_both = wrap_seq(&[&iap2, &aa]);
    Records { iap2, aa, ssa_iap2, ssa_aa, ssa_both }
}

fn de_parse(p: &[u8]) -> Option<(usize, usize)> {
    let desc = *p.first()?;
    let typ = desc >> 3;
    let siz = desc & 0x07;
    let (hl, dl) = match siz {
        0 => (1, if typ == 0 { 0 } else { 1 }),
        1 => (1, 2),
        2 => (1, 4),
        3 => (1, 8),
        4 => (1, 16),
        5 => (2, *p.get(1)? as usize),
        6 => (3, ((*p.get(1)? as usize) << 8) | *p.get(2)? as usize),
        7 => (
            5,
            ((*p.get(1)? as usize) << 24)
                | ((*p.get(2)? as usize) << 16)
                | ((*p.get(3)? as usize) << 8)
                | *p.get(4)? as usize,
        ),
        _ => return None,
    };
    if hl + dl > p.len() {
        return None;
    }
    Some((hl, dl))
}

struct Cur<'a> {
    p: &'a [u8],
    off: usize,
}

impl<'a> Cur<'a> {
    fn u16(&mut self) -> Option<u16> {
        let v = u16::from_be_bytes(self.p.get(self.off..self.off + 2)?.try_into().ok()?);
        self.off += 2;
        Some(v)
    }
    fn u32(&mut self) -> Option<u32> {
        let v = u32::from_be_bytes(self.p.get(self.off..self.off + 4)?.try_into().ok()?);
        self.off += 4;
        Some(v)
    }
    fn take_de(&mut self) -> Option<&'a [u8]> {
        let slice = self.p.get(self.off..)?;
        let (hl, dl) = de_parse(slice)?;
        let full = &slice[..hl + dl];
        self.off += hl + dl;
        Some(full)
    }
    fn skip_de(&mut self) -> Option<()> {
        self.take_de().map(|_| ())
    }
    fn continuation(&mut self) -> Option<usize> {
        let info = *self.p.get(self.off)?;
        self.off += 1;
        if self.off + info as usize > self.p.len() {
            return None;
        }
        match info {
            0 => Some(0),
            2 => {
                let v = u16::from_be_bytes(self.p.get(self.off..self.off + 2)?.try_into().ok()?);
                self.off += 2;
                Some(v as usize)
            }
            _ => None,
        }
    }
}

fn contains_uuid(pattern: &[u8], uuid: &[u8; 16]) -> bool {
    pattern.windows(16).any(|w| w == uuid)
}

fn sdp_send(stream: &mut impl Write, pdu_id: u8, tid: u16, params: &[u8]) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(5 + params.len());
    buf.push(pdu_id);
    buf.extend_from_slice(&tid.to_be_bytes());
    buf.extend_from_slice(&(params.len() as u16).to_be_bytes());
    buf.extend_from_slice(params);
    stream.write_all(&buf)
}

fn sdp_error(stream: &mut impl Write, tid: u16, code: u16) -> std::io::Result<()> {
    log(&format!("error response code=0x{code:04x}"));
    sdp_send(stream, SDP_ERROR_RSP, tid, &code.to_be_bytes())
}

fn serve_attr_blob(
    stream: &mut impl Write,
    resp_pdu: u8,
    tid: u16,
    blob: &[u8],
    offset: usize,
    maxbytes: u16,
) -> std::io::Result<()> {
    if offset > blob.len() {
        return sdp_error(stream, tid, SDP_E_INVALID_CONTINUE);
    }
    let remaining = blob.len() - offset;
    let mut chunk = remaining;
    if maxbytes != 0 && chunk > maxbytes as usize {
        chunk = maxbytes as usize;
    }
    if chunk == 0 && remaining > 0 {
        chunk = 1;
    }
    let next = offset + chunk;
    let more = next < blob.len();

    let mut params = Vec::with_capacity(2 + chunk + 3);
    params.extend_from_slice(&(chunk as u16).to_be_bytes());
    params.extend_from_slice(&blob[offset..offset + chunk]);
    if more {
        params.push(0x02);
        params.extend_from_slice(&(next as u16).to_be_bytes());
    } else {
        params.push(0x00);
    }
    sdp_send(stream, resp_pdu, tid, &params)
}

fn handle_service_search(stream: &mut impl Write, tid: u16, params: &[u8]) -> std::io::Result<()> {
    let mut c = Cur { p: params, off: 0 };
    let Some(pat) = c.take_de() else {
        return sdp_error(stream, tid, SDP_E_INVALID_SYNTAX);
    };
    let Some(_max_recs) = c.u16() else {
        return sdp_error(stream, tid, SDP_E_INVALID_SYNTAX);
    };
    if c.continuation().is_none() {
        return sdp_error(stream, tid, SDP_E_INVALID_CONTINUE);
    }
    let handles: &[u32] = if contains_uuid(pat, &AA_UUID) {
        &[AA_HANDLE]
    } else if contains_uuid(pat, &IAP2_UUID) {
        &[IAP2_HANDLE]
    } else {
        &[IAP2_HANDLE, AA_HANDLE]
    };
    let count = handles.len() as u16;
    let mut p = Vec::with_capacity(5 + handles.len() * 4);
    p.extend_from_slice(&count.to_be_bytes());
    p.extend_from_slice(&count.to_be_bytes());
    for h in handles {
        p.extend_from_slice(&h.to_be_bytes());
    }
    p.push(0x00);
    sdp_send(stream, SDP_SVC_SEARCH_RSP, tid, &p)
}

fn handle_service_attr(
    stream: &mut impl Write,
    tid: u16,
    params: &[u8],
    recs: &Records,
) -> std::io::Result<()> {
    let mut c = Cur { p: params, off: 0 };
    let Some(handle) = c.u32() else {
        return sdp_error(stream, tid, SDP_E_INVALID_SYNTAX);
    };
    let Some(maxbytes) = c.u16() else {
        return sdp_error(stream, tid, SDP_E_INVALID_SYNTAX);
    };
    if c.skip_de().is_none() {
        return sdp_error(stream, tid, SDP_E_INVALID_SYNTAX);
    }
    let Some(resume) = c.continuation() else {
        return sdp_error(stream, tid, SDP_E_INVALID_CONTINUE);
    };
    let blob = match handle {
        IAP2_HANDLE => &recs.iap2,
        AA_HANDLE => &recs.aa,
        _ => return sdp_error(stream, tid, SDP_E_INVALID_HANDLE),
    };
    serve_attr_blob(stream, SDP_SVC_ATTR_RSP, tid, blob, resume, maxbytes)
}

fn handle_search_attr(
    stream: &mut impl Write,
    tid: u16,
    params: &[u8],
    recs: &Records,
) -> std::io::Result<()> {
    let mut c = Cur { p: params, off: 0 };
    let Some(pat) = c.take_de() else {
        return sdp_error(stream, tid, SDP_E_INVALID_SYNTAX);
    };
    let Some(maxbytes) = c.u16() else {
        return sdp_error(stream, tid, SDP_E_INVALID_SYNTAX);
    };
    if c.skip_de().is_none() {
        return sdp_error(stream, tid, SDP_E_INVALID_SYNTAX);
    }
    let Some(resume) = c.continuation() else {
        return sdp_error(stream, tid, SDP_E_INVALID_CONTINUE);
    };
    let blob = if contains_uuid(pat, &AA_UUID) {
        &recs.ssa_aa
    } else if contains_uuid(pat, &IAP2_UUID) {
        &recs.ssa_iap2
    } else {
        &recs.ssa_both
    };
    serve_attr_blob(stream, SDP_SVC_SEARCH_ATTR_RSP, tid, blob, resume, maxbytes)
}

fn serve_client(stream: &mut std::fs::File, recs: &Records) {
    let mut buf = [0u8; 4096];
    loop {
        let n = match stream.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => n,
            Err(e) => {
                log(&format!("recv: {e}"));
                return;
            }
        };
        if n < 5 {
            continue;
        }
        let pdu = buf[0];
        let tid = u16::from_be_bytes([buf[1], buf[2]]);
        let plen = u16::from_be_bytes([buf[3], buf[4]]) as usize;
        if plen + 5 > n {
            let _ = sdp_error(stream, tid, SDP_E_INVALID_PDU_SIZE);
            continue;
        }
        let params = &buf[5..5 + plen];
        let result = match pdu {
            SDP_SVC_SEARCH_REQ => handle_service_search(stream, tid, params),
            SDP_SVC_ATTR_REQ => handle_service_attr(stream, tid, params, recs),
            SDP_SVC_SEARCH_ATTR_REQ => handle_search_attr(stream, tid, params, recs),
            _ => sdp_error(stream, tid, SDP_E_INVALID_SYNTAX),
        };
        if let Err(e) = result {
            log(&format!("send failed: {e}"));
            return;
        }
    }
}

fn open_l2cap_listener() -> std::io::Result<std::fs::File> {
    let fd = unsafe { libc::socket(AF_BLUETOOTH as libc::c_int, libc::SOCK_SEQPACKET, BTPROTO_L2CAP) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let addr = SockaddrL2 {
        l2_family: AF_BLUETOOTH,
        l2_psm: SDP_PSM,
        l2_bdaddr: [0; 6],
        l2_cid: 0,
        l2_bdaddr_type: 0,
    };
    let rc = unsafe {
        libc::bind(
            fd,
            &addr as *const SockaddrL2 as *const libc::sockaddr,
            std::mem::size_of::<SockaddrL2>() as libc::socklen_t,
        )
    };
    if rc < 0 {
        let e = std::io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(e);
    }
    if unsafe { libc::listen(fd, 1) } < 0 {
        let e = std::io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(e);
    }
    let timeout = libc::timeval { tv_sec: 1, tv_usec: 0 };
    unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            &timeout as *const libc::timeval as *const libc::c_void,
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        )
    };
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

pub fn run(iap2_chan: u8, aa_chan: u8, shutdown: &AtomicBool) -> std::io::Result<()> {
    let recs = build_records(iap2_chan, aa_chan);
    let listener = open_l2cap_listener()?;
    log(&format!(
        "serving iAPv2 (ch {iap2_chan}) and Android Auto (ch {aa_chan}) on L2CAP PSM 0x{SDP_PSM:04x}"
    ));

    let listen_fd = std::os::fd::AsRawFd::as_raw_fd(&listener);
    while !shutdown.load(Ordering::Relaxed) {
        let mut ra: SockaddrL2 = unsafe { std::mem::zeroed() };
        let mut ralen = std::mem::size_of::<SockaddrL2>() as libc::socklen_t;
        let cfd = unsafe {
            libc::accept(listen_fd, &mut ra as *mut SockaddrL2 as *mut libc::sockaddr, &mut ralen)
        };
        if cfd < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::WouldBlock {
                continue;
            }
            return Err(e);
        }
        let mut client = unsafe { std::fs::File::from_raw_fd(cfd) };
        serve_client(&mut client, &recs);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_both_records_with_channels() {
        let r = build_records(1, 2);
        assert_eq!(r.iap2[RFCOMM_CHAN_IDX], 1);
        assert_eq!(r.aa[RFCOMM_CHAN_IDX], 2);
        assert_eq!(r.iap2.len(), 89);
        assert_eq!(r.aa.len(), 87);
        assert_eq!(r.ssa_both[0], 0x35);
        assert_eq!(r.ssa_both[1] as usize, 89 + 87);
    }

    #[test]
    fn service_search_filters_by_uuid() {
        let mut out = Vec::new();
        let mut params = vec![0x35, 17, 0x1c];
        params.extend_from_slice(&AA_UUID);
        params.extend_from_slice(&[0x00, 0x0a, 0x00]);
        handle_service_search(&mut out, 1, &params).unwrap();
        let plen = u16::from_be_bytes([out[3], out[4]]) as usize;
        let p = &out[5..5 + plen];
        assert_eq!(&p[0..2], &1u16.to_be_bytes());
        assert_eq!(&p[4..8], &AA_HANDLE.to_be_bytes());
    }
}
