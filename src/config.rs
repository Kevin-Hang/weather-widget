// 配置持久化：%APPDATA%\WeatherWidget\config.ini（纯文本 key=value）
use crate::ffi::*;
use crate::sizing::{DEFAULT_ZOOM, MAX_ZOOM, MIN_ZOOM};
use std::collections::BTreeMap;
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
        // 允许地理编码坐标的小幅舍入，同名异地和相邻行政区分别保存。
        let tolerance = if self.city == other.city { 0.01 } else { 0.001 };
        (self.lat - other.lat).abs() <= tolerance && (self.lon - other.lon).abs() <= tolerance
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

    /// 返回已有或新建的索引。调用方在截取动画起始帧后再切换选中项。
    pub fn add_city(&mut self, loc: Location) -> Option<usize> {
        if let Some(i) = self.cities.iter().position(|c| c.same_place(&loc)) {
            return Some(i);
        }
        if self.cities.len() >= MAX_CITIES {
            return None;
        }
        self.cities.push(loc);
        Some(self.cities.len() - 1)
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
    valid_location(parts.next()?.trim(), lat, lon)
}

fn valid_location(city: &str, lat: f64, lon: f64) -> Option<Location> {
    if city.is_empty() || city.chars().any(char::is_control)
        || !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon)
    {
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
    let mut legacy_lat = None;
    let mut legacy_lon = None;
    let mut legacy_has_loc = false;
    let mut active: usize = 0;
    let mut rows = Vec::new();
    let mut indexed = BTreeMap::<usize, (&str, Option<f64>, Option<f64>)>::new();
    let mut active_location: usize = 0;

    for line in text.trim_start_matches('\u{feff}').lines() {
        let mut it = line.splitn(2, '=');
        let k = it.next().unwrap_or("").trim();
        let v = it.next().unwrap_or("").trim();
        match k {
            "city" => legacy_city = v.to_string(),
            "lat" => legacy_lat = v.parse().ok(),
            "lon" => legacy_lon = v.parse().ok(),
            "has_loc" => legacy_has_loc = v == "1",
            "location" => rows.push((rows.len(), parse_location(v))),
            "active_location" => active_location = v.parse().unwrap_or(0),
            key if key.starts_with("location") => {
                let Some((index, field)) = key["location".len()..].split_once('_') else { continue };
                let Ok(index) = index.parse::<usize>() else { continue };
                let row = indexed.entry(index).or_default();
                match field {
                    "name" => row.0 = v,
                    "lat" => row.1 = v.parse().ok(),
                    "lon" => row.2 = v.parse().ok(),
                    _ => {}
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

    if rows.iter().all(|(_, loc)| loc.is_none()) && !indexed.is_empty() {
        active = active_location;
        for (i, (name, lat, lon)) in indexed {
            if let (Some(lat), Some(lon)) = (lat, lon) {
                rows.push((i, valid_location(name, lat, lon)));
            }
        }
    }
    // 上限只限制新增。旧版超过 8 项的列表在读写和切换时仍完整保留。
    let mut selected = None;
    for (i, loc) in rows {
        let Some(loc) = loc else { continue };
        let index = c.cities.iter().position(|saved| saved.same_place(&loc)).unwrap_or_else(|| {
            c.cities.push(loc);
            c.cities.len() - 1
        });
        if i == active {
            selected = Some(index);
        }
    }
    if c.cities.is_empty() && legacy_has_loc {
        if let Some(loc) = legacy_lat.zip(legacy_lon).and_then(|(lat, lon)| valid_location(&legacy_city, lat, lon)) {
            c.cities.push(loc);
        }
    }
    c.active_city = selected.unwrap_or_else(|| active.min(c.cities.len().saturating_sub(1)));
    c
}

fn serialize(c: &Config) -> String {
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
    text
}

pub fn save(c: &Config) {
    let _ = fs::write(path(), serialize(c));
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
    fn full_list_accepts_existing_without_overwriting_current() {
        let mut c = Config::default();
        for i in 0..MAX_CITIES {
            let idx = c.add_city(Location {
                city: format!("城市{i}"),
                lat: i as f64,
                lon: i as f64,
            });
            assert_eq!(idx, Some(i));
        }
        assert_eq!(c.cities.len(), MAX_CITIES);
        c.active_city = 3;
        let before = serialize(&c);
        assert_eq!(c.add_city(Location { city: "城市2".into(), lat: 2.01, lon: 2.01 }), Some(2));
        assert_eq!(c.add_city(Location { city: "上海".into(), lat: 31.22, lon: 121.46 }), None);
        assert_eq!(serialize(&c), before);
    }

    #[test]
    fn indexed_preview_preserves_order_selection_and_extra_cities() {
        let mut raw = String::from("city=杭州\nlat=30.27\nlon=120.15\nhas_loc=1\nactive_location=4\n");
        for i in (0..10).rev() {
            raw.push_str(&format!("location{i}_lon=120\nlocation{i}_name=地点{i}\nlocation{i}_lat={i}\n"));
        }
        raw.push_str("location2_lat=NaN\n");
        let c = parse(&raw);
        assert_eq!(c.cities.len(), 9);
        assert_eq!(c.active_city, 3);
        assert_eq!(c.current().unwrap().city, "地点4");
        let restored = parse(&serialize(&c));
        assert_eq!(restored.cities, c.cities);
        assert_eq!(restored.active_city, c.active_city);
    }

    #[test]
    fn nearby_districts_and_distant_namesakes_are_distinct() {
        let c = parse("location=31.24,121.48,黄浦区\nlocation=31.22222,121.45806,上海\nlocation=46,125,上海\n");
        assert_eq!(c.cities.len(), 3);
        assert_eq!(parse(&serialize(&c)).cities, c.cities);
    }
}
