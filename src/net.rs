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
    fn WinHttpQueryHeaders(
        request: HANDLE, level: DWORD, name: LPCWSTR, buffer: *mut c_void,
        length: *mut DWORD, index: *mut DWORD,
    ) -> BOOL;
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

pub fn http_get(url: &str) -> Result<String, String> {
    let rest = url.strip_prefix("https://").ok_or("需要 HTTPS")?;
    let (server, resource) = rest.split_once('/').ok_or("无效 URL")?;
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

        let host = w(server);
        let connect = WinHttpConnect(session, host.as_ptr(), 443, 0);
        if connect.is_null() {
            WinHttpCloseHandle(session);
            return Err("WinHttpConnect 失败".into());
        }

        let verb = w("GET");
        let path = w(&format!("/{resource}"));
        let accept: [u16; 2] = [b'*' as u16, 0];
        let accept_types: [*const u16; 2] = [accept.as_ptr(), std::ptr::null()];
        let request = WinHttpOpenRequest(
            connect,
            verb.as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            accept_types.as_ptr(),
            WINHTTP_FLAG_SECURE,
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

        let result = read_response(request);
        WinHttpCloseHandle(request);
        WinHttpCloseHandle(connect);
        WinHttpCloseHandle(session);
        result
    }
}

unsafe fn read_response(request: HANDLE) -> Result<String, String> {
    const STATUS_AS_NUMBER: DWORD = 19 | 0x2000_0000;
    let mut status: DWORD = 0;
    let mut len = std::mem::size_of::<DWORD>() as DWORD;
    if WinHttpQueryHeaders(
        request, STATUS_AS_NUMBER, std::ptr::null(), (&mut status as *mut DWORD).cast(),
        &mut len, std::ptr::null_mut(),
    ) == 0 || !(200..300).contains(&status) {
        return Err(format!("HTTP 状态异常 {status}"));
    }
    let mut body = Vec::with_capacity(16 * 1024);
    let mut buf = [0u8; 8192];
    loop {
        let mut read = 0;
        if WinHttpReadData(request, buf.as_mut_ptr().cast(), buf.len() as DWORD, &mut read) == 0 {
            return Err("读取响应失败".into());
        }
        if read == 0 {
            break;
        }
        if body.len() + read as usize > 4 * 1024 * 1024 {
            return Err("响应过大".into());
        }
        body.extend_from_slice(&buf[..read as usize]);
    }
    String::from_utf8(body).map_err(|_| "响应不是 UTF-8".to_string())
}
