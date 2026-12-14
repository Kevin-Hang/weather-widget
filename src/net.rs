// WinHTTP 同步请求：走系统 TLS 与系统代理，不引入任何第三方网络库。
#![allow(non_snake_case)]

use crate::ffi::*;
use std::ffi::c_void;

type WORD = u16;

const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: DWORD = 4;
const WINHTTP_FLAG_SECURE: DWORD = 0x0080_0000;

#[link(name = "winhttp")]
extern "system" {
    fn WinHttpOpen(
        pszAgentW: LPCWSTR,
        dwAccessType: DWORD,
        pszProxyW: LPCWSTR,
        pszProxyBypassW: LPCWSTR,
        dwFlags: DWORD,
    ) -> HANDLE;
    fn WinHttpConnect(hSession: HANDLE, pswzServerName: LPCWSTR, nServerPort: WORD, dwReserved: DWORD) -> HANDLE;
    fn WinHttpOpenRequest(
        hConnect: HANDLE,
        pszVerbW: LPCWSTR,
        pszObjectName: LPCWSTR,
        pszVersion: LPCWSTR,
        pszReferrer: LPCWSTR,
        ppwszAcceptTypes: *const *const u16,
        dwFlags: DWORD,
    ) -> HANDLE;
    fn WinHttpSendRequest(
        hRequest: HANDLE,
        lpszHeaders: LPCWSTR,
        dwHeadersLength: DWORD,
        lpOptional: *mut c_void,
        dwOptionalLength: DWORD,
        dwTotalLength: DWORD,
        dwContext: usize,
    ) -> BOOL;
    fn WinHttpReceiveResponse(hRequest: HANDLE, lpReserved: *mut c_void) -> BOOL;
    fn WinHttpQueryDataAvailable(hRequest: HANDLE, lpdwNumberOfBytesAvailable: *mut DWORD) -> BOOL;
    fn WinHttpReadData(
        hRequest: HANDLE,
        lpBuffer: *mut c_void,
        dwNumberOfBytesToRead: DWORD,
        lpdwNumberOfBytesRead: *mut DWORD,
    ) -> BOOL;
    fn WinHttpCloseHandle(hInternet: HANDLE) -> BOOL;
    fn WinHttpSetTimeouts(
        hInternet: HANDLE,
        dwResolveTimeout: DWORD,
        dwConnectTimeout: DWORD,
        dwSendTimeout: DWORD,
        dwReceiveTimeout: DWORD,
    ) -> BOOL;
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Url {
    https: bool,
    host: String,
    port: u16,
    path: String,
}

fn parse_url(url: &str) -> Result<Url, String> {
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("不支持的协议".into());
    };
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match hostport.rfind(':') {
        Some(i) => (
            hostport[..i].to_string(),
            hostport[i + 1..].parse::<u16>().unwrap_or(if https { 443 } else { 80 }),
        ),
        None => (hostport.to_string(), if https { 443 } else { 80 }),
    };
    Ok(Url { https, host, port, path: path.to_string() })
}

pub fn http_get(url: &str) -> Result<String, String> {
    let u = parse_url(url)?;
    unsafe {
        let agent = w("WeatherWidget/1.0");
        let session = WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHttpOpen 失败".into());
        }
        WinHttpSetTimeouts(session, 8000, 8000, 10000, 15000);

        let host = w(&u.host);
        let connect = WinHttpConnect(session, host.as_ptr(), u.port, 0);
        if connect.is_null() {
            WinHttpCloseHandle(session);
            return Err("WinHttpConnect 失败".into());
        }

        let verb = w("GET");
        let path = w(&u.path);
        let accept: [u16; 2] = [b'*' as u16, 0];
        let accept_types: [*const u16; 2] = [accept.as_ptr(), std::ptr::null()];
        let flags = if u.https { WINHTTP_FLAG_SECURE } else { 0 };
        let request = WinHttpOpenRequest(
            connect,
            verb.as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            accept_types.as_ptr(),
            flags,
        );
        if request.is_null() {
            WinHttpCloseHandle(connect);
            WinHttpCloseHandle(session);
            return Err("WinHttpOpenRequest 失败".into());
        }

        let headers = w("Accept: application/json\r\nUser-Agent: WeatherWidget/1.0\r\n");
        let ok = WinHttpSendRequest(
            request,
            headers.as_ptr(),
            (headers.len() - 1) as DWORD,
            std::ptr::null_mut(),
            0,
            0,
            0,
        );
        if ok == 0 || WinHttpReceiveResponse(request, std::ptr::null_mut()) == 0 {
            WinHttpCloseHandle(request);
            WinHttpCloseHandle(connect);
            WinHttpCloseHandle(session);
            return Err("网络请求失败".into());
        }

        let mut body: Vec<u8> = Vec::with_capacity(16 * 1024);
        loop {
            let mut avail: DWORD = 0;
            if WinHttpQueryDataAvailable(request, &mut avail) == 0 || avail == 0 {
                break;
            }
            let mut buf = vec![0u8; avail as usize];
            let mut read: DWORD = 0;
            if WinHttpReadData(request, buf.as_mut_ptr() as *mut c_void, avail, &mut read) == 0 || read == 0 {
                break;
            }
            buf.truncate(read as usize);
            body.extend_from_slice(&buf);
            if body.len() > 4 * 1024 * 1024 {
                break;
            }
        }

        WinHttpCloseHandle(request);
        WinHttpCloseHandle(connect);
        WinHttpCloseHandle(session);

        String::from_utf8(body).map_err(|_| "响应不是 UTF-8".to_string())
    }
}
