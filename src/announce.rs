//! Shows the player to phones in the home network. Soloist announces itself on one network adapter
//! only, and on a PC with Hyper-V, WSL or a VPN that is often a virtual one no phone can see. So
//! Windows' own DNS service announces it here on every adapter.

use std::ffi::c_void;
use windows_sys::Win32::NetworkManagement::Dns::*;
use windows_sys::Win32::NetworkManagement::IpHelper::*;
use windows_sys::Win32::System::SystemInformation::{ComputerNameDnsHostname, GetComputerNameExW};

const AF_INET: u32 = 2;
/// Windows has taken the request and works on it.
const PENDING: u32 = 9506;

/// The port on which this program listens at this address (0 = every adapter).
fn port_of(pid: u32, address: u32) -> Option<u16> {
    let mut size = 0u32;
    // Entries of four bytes, so the table is aligned. It can grow between the calls.
    let mut table: Vec<u32> = Vec::new();
    for _ in 0..5 {
        let at: *mut c_void = if table.is_empty() { std::ptr::null_mut() } else { table.as_mut_ptr().cast() };
        // SAFETY: `size` is the size of `table` in bytes.
        if unsafe { GetExtendedTcpTable(at, &mut size, 0, AF_INET, TCP_TABLE_OWNER_PID_LISTENER, 0) } == 0 && !table.is_empty() {
            let rows = table[1..].chunks_exact(6).take(table[0] as usize);
            // A row: state, local address, local port, remote address, remote port, program.
            return rows.into_iter().find(|r| r[5] == pid && r[1] == address).map(|r| u16::from_be(r[2] as u16));
        }
        size += 1024;
        table = vec![0; size as usize / 4 + 1];
        size = table.len() as u32 * 4;
    }
    None
}

/// The port on which phones reach the player.
pub fn lan_port(pid: u32) -> Option<u16> {
    port_of(pid, 0)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn host() -> Option<String> {
    let mut name = [0u16; 256];
    let mut len = name.len() as u32;
    // SAFETY: `len` is the size of `name`.
    let ok = unsafe { GetComputerNameExW(ComputerNameDnsHostname, name.as_mut_ptr(), &mut len) };
    (ok != 0).then(|| String::from_utf16_lossy(&name[..len as usize]))
}

unsafe extern "system" fn done(_: u32, _: *const c_void, _: *const DNS_SERVICE_INSTANCE) {}

/// Announced for as long as this is kept.
pub struct Announcement {
    pub port: u16,
    request: DNS_SERVICE_REGISTER_REQUEST,
}

impl Announcement {
    pub fn new(port: u16) -> Option<Announcement> {
        let host = host()?;
        let name = wide(&format!("Tonearm-{host}._spotify-connect._tcp.local"));
        let host = wide(&format!("{host}.local"));
        let pairs = [("CPath", "/zc"), ("VERSION", "1.0"), ("Stack", "SP")].map(|(k, v)| (wide(k), wide(v)));
        let (keys, values) = (pairs.each_ref().map(|p| p.0.as_ptr()), pairs.each_ref().map(|p| p.1.as_ptr()));
        // SAFETY: every text ends with a zero and Windows copies them all.
        let instance = unsafe {
            DnsServiceConstructInstance(name.as_ptr(), host.as_ptr(), std::ptr::null(), std::ptr::null(), port, 0, 0, 3, keys.as_ptr(), values.as_ptr())
        };
        if instance.is_null() {
            return None;
        }
        let request = DNS_SERVICE_REGISTER_REQUEST {
            Version: DNS_QUERY_REQUEST_VERSION1 as u32,
            InterfaceIndex: 0,
            pServiceInstance: instance,
            pRegisterCompletionCallback: Some(done),
            ..Default::default()
        };
        // SAFETY: the request is complete and its instance is never freed.
        (unsafe { DnsServiceRegister(&request, std::ptr::null_mut()) } == PENDING).then_some(Announcement { port, request })
    }
}

impl Drop for Announcement {
    fn drop(&mut self) {
        // SAFETY: the same request as when it began. Windows goes on with it after this call, so the
        // instance (some hundred bytes) is left alone.
        unsafe { DnsServiceDeRegister(&self.request, std::ptr::null_mut()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_programs_port_is_found() {
        // This PC only: a test must not make Windows Firewall ask. Other tests listen on 127.0.0.1.
        let l = std::net::TcpListener::bind("127.0.0.2:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let here = u32::from_ne_bytes([127, 0, 0, 2]);
        assert_eq!(port_of(std::process::id(), here), Some(port));
        assert_eq!(lan_port(std::process::id()), None);
    }
}
