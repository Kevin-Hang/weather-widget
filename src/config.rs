// 配置持久化：%APPDATA%\WeatherWidget\config.ini（纯文本 key=value）
use crate::ffi::*;
use crate::sizing::{DEFAULT_ZOOM, MAX_ZOOM, MIN_ZOOM};
use std::fs;

pub const MAX_CITIES: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    pub city: String,
    pub lat: f64,
    pub lon: f64,
}

impl Location {
    pub fn same_place(&self, other: &Location) -> bool {
        (self.lat - other.lat).abs() < 0.05 && (self.lon - other.lon).abs() < 0.05
    }
}

#[derive(Clone)]
pub struct Config {
    pub cities: Vec<Location>,
    pub active_city: usize,
    pub fahrenheit: bool,
    pub topmost: bool,
    pub x: i32,
    pub y: i32,
    pub has_pos: bool,
    pub zoom: i32,
}

impl Config {
    pub fn current(&self) -> Option<&Location> {
        self.cities.get(self.active_city).or_else(|| self.cities.first())
    }

    /// 添加或激活城市，返回最终索引以及是否为新增项。
    pub fn upsert_city(&mut self, loc: Location) -> (usize, bool) {
        if let Some(i) = self.cities.iter().position(|c| c.same_place(&loc) || c.city == loc.city) {
            self.active_city = i;
            return (i, false);
        }
        if self.cities.len() >= MAX_CITIES {
            let i = self.active_city.min(self.cities.len() - 1);
            self.cities[i] = loc;
            return (i, true);
        }
        self.cities.push(loc);
        self.active_city = self.cities.len() - 1;
        (self.active_city, true)
    }

    /// 移除指定城市（至少保留 1 个），返回是否成功。
    pub fn remove_city(&mut self, index: usize) -> bool {
        if self.cities.len() <= 1 || index >= self.cities.len() {
            return false;
        }
        self.cities.remove(index);
        if self.active_city >= self.cities.len() {
            self.active_city = self.cities.len() - 1;
        } else if index < self.active_city {
            self.active_city -= 1;
        }
        true
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            cities: Vec::new(),
            active_city: 0,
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

fn parse_location(v: &str) -> Option<Location> {
    let mut parts = v.splitn(3, ',');
    let lat: f64 = parts.next()?.trim().parse().ok()?;
    let lon: f64 = parts.next()?.trim().parse().ok()?;
    let city = parts.next()?.trim();
    if city.is_empty() || !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    Some(Location { city: city.to_string(), lat, lon })
}

fn sanitize_city_name(name: &str) -> String {
    name.chars().filter(|&ch| ch != '\r' && ch != '\n').collect()
}

fn parse(text: &str) -> Config {
    let mut c = Config::default();
    let mut legacy_city = String::new();
    let mut legacy_lat = 0.0f64;
    let mut legacy_lon = 0.0f64;
    let mut legacy_has_loc = false;
    let mut active: usize = 0;

    for line in text.lines() {
        let mut it = line.splitn(2, '=');
        let k = it.next().unwrap_or("").trim();
        let v = it.next().unwrap_or("").trim();
        match k {
            "city" => legacy_city = v.to_string(),
            "lat" => legacy_lat = v.parse().unwrap_or(0.0),
            "lon" => legacy_lon = v.parse().unwrap_or(0.0),
            "has_loc" => legacy_has_loc = v == "1",
            "location" => {
                if c.cities.len() < MAX_CITIES {
                    if let Some(loc) = parse_location(v) {
                        if !c.cities.iter().any(|x| x.same_place(&loc) || x.city == loc.city) {
                            c.cities.push(loc);
                        }
                    }
                }
            }
            "active_city" => active = v.parse().unwrap_or(0),
            "fahrenheit" => c.fahrenheit = v == "1",
            "topmost" => c.topmost = v == "1",
            "x" => c.x = v.parse().unwrap_or(0),
            "y" => c.y = v.parse().unwrap_or(0),
            "has_pos" => c.has_pos = v == "1",
            "zoom" => c.zoom = v.parse().unwrap_or(DEFAULT_ZOOM).clamp(MIN_ZOOM, MAX_ZOOM),
            _ => {}
        }
    }

    if c.cities.is_empty() && legacy_has_loc && !legacy_city.is_empty()
        && (-90.0..=90.0).contains(&legacy_lat) && (-180.0..=180.0).contains(&legacy_lon)
    {
        c.cities.push(Location { city: legacy_city, lat: legacy_lat, lon: legacy_lon });
    }
    if !c.cities.is_empty() {
        c.active_city = active.min(c.cities.len() - 1);
    }
    c
}

pub fn save(c: &Config) {
    let mut text = String::new();
    if let Some(cur) = c.current() {
        text.push_str(&format!(
            "city={}\nlat={}\nlon={}\nhas_loc=1\n",
            sanitize_city_name(&cur.city),
            cur.lat,
            cur.lon,
        ));
    } else {
        text.push_str("city=\nlat=0\nlon=0\nhas_loc=0\n");
    }
    text.push_str(&format!("active_city={}\n", c.active_city));
    for loc in &c.cities {
        text.push_str(&format!(
            "location={},{},{}\n",
            loc.lat,
            loc.lon,
            sanitize_city_name(&loc.city),
        ));
    }
    text.push_str(&format!(
        "fahrenheit={}\ntopmost={}\nx={}\ny={}\nhas_pos={}\nzoom={}\n",
        if c.fahrenheit { 1 } else { 0 },
        if c.topmost { 1 } else { 0 },
        c.x,
        c.y,
        if c.has_pos { 1 } else { 0 },
        c.zoom,
    ));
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

    #[test]
    fn legacy_single_city_migrates_to_cities_list() {
        let c = parse("city=苏州\nlat=31.2996\nlon=120.5853\nhas_loc=1\n");
        assert_eq!(c.cities.len(), 1);
        assert_eq!(c.active_city, 0);
        assert_eq!(c.current().unwrap().city, "苏州");
    }

    #[test]
    fn multi_city_roundtrip_and_dedup() {
        let raw = "\
city=上海
lat=31.2304
lon=121.4737
has_loc=1
active_city=1
location=31.2996,120.5853,苏州
location=31.2304,121.4737,上海
location=31.2310,121.4740,上海重复坐标
location=35.6762,139.6503,东京, 日本
";
        let mut c = parse(raw);
        assert_eq!(c.cities.len(), 3);
        assert_eq!(c.active_city, 1);
        assert_eq!(c.cities[0].city, "苏州");
        assert_eq!(c.cities[1].city, "上海");
        assert_eq!(c.cities[2].city, "东京, 日本");

        // 移除活跃项之前的城市，active_city 前移保持指向同一城市
        assert!(c.remove_city(0));
        assert_eq!(c.active_city, 0);
        assert_eq!(c.current().unwrap().city, "上海");

        // 移除最后一个之后只剩 1 个，不允许再删除
        assert!(c.remove_city(1));
        assert_eq!(c.cities.len(), 1);
        assert!(!c.remove_city(0));
    }

    #[test]
    fn upsert_reuses_existing_and_caps_at_max() {
        let mut c = Config::default();
        for i in 0..MAX_CITIES {
            let (idx, added) = c.upsert_city(Location {
                city: format!("城市{i}"),
                lat: i as f64,
                lon: i as f64,
            });
            assert_eq!(idx, i);
            assert!(added);
        }
        assert_eq!(c.cities.len(), MAX_CITIES);
        let (idx, added) = c.upsert_city(Location { city: "城市2".into(), lat: 2.01, lon: 2.01 });
        assert_eq!(idx, 2);
        assert!(!added);
    }
}
