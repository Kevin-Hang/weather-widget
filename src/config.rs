// 配置持久化：%APPDATA%\WeatherWidget\config.ini（纯文本 key=value）
use crate::ffi::*;
use crate::sizing::{DEFAULT_ZOOM, MAX_ZOOM, MIN_ZOOM};
use std::fs;

#[derive(Clone)]
pub struct Config {
    pub city: String,
    pub lat: f64,
    pub lon: f64,
    pub has_loc: bool,
    pub fahrenheit: bool,
    pub topmost: bool,
    pub x: i32,
    pub y: i32,
    pub has_pos: bool,
    pub zoom: i32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            city: String::new(),
            lat: 0.0,
            lon: 0.0,
            has_loc: false,
            fahrenheit: false,
            topmost: false,
            x: 0,
            y: 0,
            has_pos: false,
            zoom: DEFAULT_ZOOM,
        }
    }
}

fn dir() -> String {
    unsafe {
        let name: Vec<u16> = "APPDATA\0".encode_utf16().collect();
        let mut buf = vec![0u16; 512];
        let n = GetEnvironmentVariableW(name.as_ptr(), buf.as_mut_ptr(), buf.len() as DWORD);
        let base = if n > 0 && (n as usize) < buf.len() {
            String::from_utf16_lossy(&buf[..n as usize])
        } else {
            ".".to_string()
        };
        let full = format!("{}\\WeatherWidget", base);
        let w: Vec<u16> = full.encode_utf16().chain(std::iter::once(0)).collect();
        CreateDirectoryW(w.as_ptr(), std::ptr::null_mut());
        full
    }
}

pub fn path() -> String {
    format!("{}\\config.ini", dir())
}

pub fn load() -> Config {
    parse(&fs::read_to_string(path()).unwrap_or_default())
}

fn parse(text: &str) -> Config {
    let mut c = Config::default();
    for line in text.lines() {
        let mut it = line.splitn(2, '=');
        let k = it.next().unwrap_or("").trim();
        let v = it.next().unwrap_or("").trim();
        match k {
            "city" => c.city = v.to_string(),
            "lat" => c.lat = v.parse().unwrap_or(0.0),
            "lon" => c.lon = v.parse().unwrap_or(0.0),
            "has_loc" => c.has_loc = v == "1",
            "fahrenheit" => c.fahrenheit = v == "1",
            "topmost" => c.topmost = v == "1",
            "x" => c.x = v.parse().unwrap_or(0),
            "y" => c.y = v.parse().unwrap_or(0),
            "has_pos" => c.has_pos = v == "1",
            "zoom" => c.zoom = v.parse().unwrap_or(DEFAULT_ZOOM).clamp(MIN_ZOOM, MAX_ZOOM),
            _ => {}
        }
    }
    c
}

pub fn save(c: &Config) {
    let text = format!(
        "city={}\nlat={}\nlon={}\nhas_loc={}\nfahrenheit={}\ntopmost={}\nx={}\ny={}\nhas_pos={}\nzoom={}\n",
        c.city,
        c.lat,
        c.lon,
        if c.has_loc { 1 } else { 0 },
        if c.fahrenheit { 1 } else { 0 },
        if c.topmost { 1 } else { 0 },
        c.x,
        c.y,
        if c.has_pos { 1 } else { 0 },
        c.zoom,
    );
    let _ = fs::write(path(), text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_is_optional_and_bounded() {
        assert_eq!(parse("city=苏州\nx=80").zoom, DEFAULT_ZOOM);
        assert_eq!(parse("zoom=abc").zoom, DEFAULT_ZOOM);
        assert_eq!(parse("zoom=-30").zoom, MIN_ZOOM);
        assert_eq!(parse("zoom=202").zoom, MAX_ZOOM);
        assert_eq!(parse("zoom=93").zoom, 93);
    }
}
