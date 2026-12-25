use std::{
    collections::BTreeMap,
    net::{IpAddr, SocketAddr},
};

#[derive(PartialEq, Eq)]
pub(crate) struct Phone {
    pub name: String,
    pub addr: SocketAddr,
}
pub(crate) type Phones = BTreeMap<String, Phone>;

fn usable(addr: SocketAddr) -> bool {
    match addr.ip().to_canonical() {
        IpAddr::V4(ip) => {
            !ip.is_loopback() && !ip.is_multicast() && ip.octets()[0] != 0 && ip.octets()[0] < 240
        }
        IpAddr::V6(ip) => {
            !ip.is_unspecified()
                && !ip.is_loopback()
                && !ip.is_multicast()
                && (!ip.is_unicast_link_local()
                    || matches!(addr, SocketAddr::V6(v) if v.scope_id()!=0))
        }
    }
}

pub(crate) fn short_name(name: &str) -> &str {
    &name[..name.floor_char_boundary(64)]
}

#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use std::{
        ffi::{c_char, c_void, CStr, CString},
        ptr,
    };
    type Append = extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char);
    unsafe extern "C" {
        fn mobile_start(
            port: u16,
            host: *const c_char,
            name: *const c_char,
            prefix: *const c_char,
        ) -> *mut c_void;
        fn mobile_snapshot(handle: *mut c_void, out: *mut c_void, append: Append) -> bool;
        fn mobile_stop(handle: *mut c_void);
    }

    pub(crate) struct Service(*mut c_void);
    impl Service {
        pub fn advertise(port: u16, host: &str, name: &str, fp: &str) -> Self {
            let (Ok(host), Ok(name), Ok(fp)) = (
                CString::new(host),
                CString::new(short_name(name)),
                CString::new(&fp[..16]),
            ) else {
                return Self(ptr::null_mut());
            };
            // DNSServiceRegister 在返回前复制字符串与 TXT。
            Self(unsafe { mobile_start(port, host.as_ptr(), name.as_ptr(), fp.as_ptr()) })
        }
        pub fn browse() -> Self {
            Self(unsafe { mobile_start(0, ptr::null(), ptr::null(), ptr::null()) })
        }
        pub fn snapshot(&self, phones: &mut Phones) -> bool {
            extern "C" fn append(
                out: *mut c_void,
                id: *const c_char,
                name: *const c_char,
                addr: *const c_char,
            ) {
                // 仅在同步的 mobile_snapshot 内使用，NSString 以 UTF-8 输出。
                let (phones, id, name, addr) = unsafe {
                    (
                        &mut *out.cast::<Phones>(),
                        CStr::from_ptr(id),
                        CStr::from_ptr(name),
                        CStr::from_ptr(addr),
                    )
                };
                let (Ok(id), Ok(name), Ok(addr)) = (id.to_str(), name.to_str(), addr.to_str())
                else {
                    return;
                };
                let Ok(addr) = addr.parse::<SocketAddr>() else {
                    return;
                };
                if !usable(addr) || !crate::auth::valid_device(id, name) {
                    return;
                }
                if phones
                    .get(id)
                    .is_none_or(|old| (addr.is_ipv6(), addr) < (old.addr.is_ipv6(), old.addr))
                {
                    phones.insert(
                        id.to_owned(),
                        Phone {
                            name: name.to_owned(),
                            addr,
                        },
                    );
                }
            }
            !self.0.is_null()
                && unsafe { mobile_snapshot(self.0, ptr::from_mut(phones).cast(), append) }
        }
    }
    impl Drop for Service {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { mobile_stop(self.0) }
            }
        }
    }
}
#[cfg(target_os = "macos")]
pub(crate) use native::Service;

#[cfg(not(target_os = "macos"))]
pub(crate) struct Service;
#[cfg(not(target_os = "macos"))]
impl Service {
    pub fn advertise(_: u16, _: &str, _: &str, _: &str) -> Self {
        Self
    }
    pub fn browse() -> Self {
        Self
    }
    pub fn snapshot(&self, _: &mut Phones) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn txt_names_and_resolved_addresses() {
        assert_eq!(short_name(&"中".repeat(22)), "中".repeat(21));
        assert_eq!(short_name(&"a".repeat(65)).len(), 64);
        for addr in [
            "0.0.0.0:1",
            "127.0.0.1:1",
            "255.255.255.255:1",
            "224.0.0.1:1",
            "[::]:1",
            "[::1]:1",
            "[::ffff:127.0.0.1]:1",
            "[fe80::1]:1",
            "[ff02::1]:1",
        ] {
            assert!(!usable(addr.parse().unwrap()), "{addr}");
        }
        for addr in ["192.168.1.2:80", "[fe80::1%6]:80", "[fd00::123]:80"] {
            assert!(usable(addr.parse().unwrap()), "{addr}");
        }
    }
}
