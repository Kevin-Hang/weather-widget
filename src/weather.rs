// 天气数据模型与 Open-Meteo 接口（免密钥）。
use crate::json::{self, Json};
use crate::net::http_get;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Icon {
    ClearDay,
    ClearNight,
    PartlyDay,
    PartlyNight,
    Cloudy,
    Fog,
    Drizzle,
    Rain,
    Snow,
    Thunder,
}

#[derive(Clone)]
pub struct Current {
    pub temp: f64,
    pub feels: f64,
    pub humidity: f64,
    pub wind: f64,
    pub code: i32,
    pub is_day: bool,
}

#[derive(Clone)]
pub struct Hour {
    pub label: String,
    pub temp: Option<f64>,
    pub code: Option<i32>,
    pub is_day: Option<bool>,
}

#[derive(Clone)]
pub struct Day {
    pub label: String,
    pub code: Option<i32>,
    pub tmax: Option<f64>,
    pub tmin: Option<f64>,
}

#[derive(Clone)]
pub struct Weather {
    pub current: Current,
    pub hours: Vec<Hour>,
    pub days: Vec<Day>,
    pub aqi: Option<f64>,
    pub fahrenheit: bool,
}

pub fn code_to_icon(code: i32, is_day: bool) -> Icon {
    match code {
        0 | 1 => {
            if is_day {
                Icon::ClearDay
            } else {
                Icon::ClearNight
            }
        }
        2 => {
            if is_day {
                Icon::PartlyDay
            } else {
                Icon::PartlyNight
            }
        }
        3 => Icon::Cloudy,
        45 | 48 => Icon::Fog,
        51..=57 => Icon::Drizzle,
        61..=67 | 80..=82 => Icon::Rain,
        71..=77 | 85 | 86 => Icon::Snow,
        95..=99 => Icon::Thunder,
        _ => Icon::Cloudy,
    }
}

pub fn code_to_text(code: i32) -> &'static str {
    match code {
        0 => "晴",
        1 => "大部晴朗",
        2 => "多云",
        3 => "阴",
        45 => "雾",
        48 => "雾凇",
        51 | 53 | 55 => "毛毛雨",
        56 | 57 => "冻毛毛雨",
        61 => "小雨",
        63 => "中雨",
        65 => "大雨",
        66 | 67 => "冻雨",
        71 => "小雪",
        73 => "中雪",
        75 => "大雪",
        77 => "米雪",
        80 => "阵雨",
        81 => "强阵雨",
        82 => "暴雨",
        85 => "阵雪",
        86 => "强阵雪",
        95 => "雷阵雨",
        96 | 99 => "雷暴伴冰雹",
        _ => "未知",
    }
}

pub fn aqi_text(aqi: f64) -> &'static str {
    if aqi <= 50.0 {
        "优"
    } else if aqi <= 100.0 {
        "良"
    } else if aqi <= 150.0 {
        "轻度污染"
    } else if aqi <= 200.0 {
        "中度污染"
    } else if aqi <= 300.0 {
        "重度污染"
    } else {
        "严重污染"
    }
}

fn weekday_index(y: i32, m: i32, d: i32) -> usize {
    let (y, m) = if m < 3 { (y - 1, m + 12) } else { (y, m) };
    let k = y % 100;
    let j = y / 100;
    let h = (d + (13 * (m + 1)) / 5 + k + k / 4 + j / 4 + 5 * j).rem_euclid(7);
    ((h + 5) % 7) as usize // 0 = 周一
}

const WEEK: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];

fn day_label(date: &str, index: usize) -> String {
    if index == 0 {
        return "今天".into();
    }
    if index == 1 {
        return "明天".into();
    }
    let parts: Vec<&str> = date.split('-').collect();
    if parts.len() == 3 {
        let y = parts[0].parse::<i32>().unwrap_or(2026);
        let m = parts[1].parse::<i32>().unwrap_or(1);
        let d = parts[2].parse::<i32>().unwrap_or(1);
        return WEEK[weekday_index(y, m, d)].to_string();
    }
    format!("第{}天", index + 1)
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn checked_location(city: String, lat: f64, lon: f64) -> Result<(String, f64, f64), String> {
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon)
        || city.chars().any(char::is_control) || city.len() > 256 {
        return Err("无效的城市或坐标".into());
    }
    Ok((city, lat, lon))
}

/// IP 定位，返回 (城市名, 纬度, 经度)
pub fn locate_by_ip() -> Result<(String, f64, f64), String> {
    let body = http_get("https://ipwho.is/?fields=success,city,latitude,longitude")?;
    let j = json::parse(&body).ok_or("定位响应解析失败")?;
    if !matches!(j.get("success"), Some(Json::Bool(true))) {
        return Err("定位失败".into());
    }
    let city = j.get("city").and_then(|v| v.str()).unwrap_or("未知").to_string();
    let lat = j.get("latitude").and_then(|v| v.f64()).ok_or("缺少纬度")?;
    let lon = j.get("longitude").and_then(|v| v.f64()).ok_or("缺少经度")?;
    checked_location(city, lat, lon)
}

/// 城市名 → 经纬度
pub fn geocode(name: &str) -> Result<(String, f64, f64), String> {
    let url = format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={}&count=1&language=zh&format=json",
        percent_encode(name)
    );
    let body = http_get(&url)?;
    let j = json::parse(&body).ok_or("地理编码解析失败")?;
    let arr = j.get("results").and_then(|v| v.arr()).ok_or("未找到该城市")?;
    let first = arr.first().ok_or("未找到该城市")?;
    let lat = first.get("latitude").and_then(|v| v.f64()).ok_or("缺少纬度")?;
    let lon = first.get("longitude").and_then(|v| v.f64()).ok_or("缺少经度")?;
    let mut city = first.get("name").and_then(|v| v.str()).unwrap_or(name).to_string();
    if let Some(admin) = first.get("admin1").and_then(|v| v.str()) {
        if !admin.is_empty() && admin != city && city.chars().all(|c| c.is_ascii()) {
            // 英文名保留省份，便于区分同名城市
            city = format!("{}·{}", city, admin);
        }
    }
    checked_location(city, lat, lon)
}

/// 把 IP 定位得到的（通常是英文）城市名换成中文名；坐标偏差过大则放弃
pub fn localize_name(name: &str, lat: f64, lon: f64) -> Option<String> {
    let (zh, la, lo) = geocode(name).ok()?;
    if (la - lat).abs() < 1.5 && (lo - lon).abs() < 1.5 {
        Some(zh)
    } else {
        None
    }
}

// 网络和缓存始终使用摄氏度与 km/h。只转换用于显示的副本。
impl Weather {
    pub fn for_display(&self, fahrenheit: bool) -> Self {
        let mut wx = self.clone();
        if fahrenheit && !wx.fahrenheit {
            let to_f = |c: f64| c * 1.8 + 32.0;
            wx.current.temp = to_f(wx.current.temp);
            wx.current.feels = to_f(wx.current.feels);
            wx.current.wind /= 1.609344;
            for hour in &mut wx.hours {
                hour.temp = hour.temp.map(to_f);
            }
            for day in &mut wx.days {
                day.tmin = day.tmin.map(to_f);
                day.tmax = day.tmax.map(to_f);
            }
            wx.fahrenheit = true;
        }
        wx
    }
}

pub fn fetch(lat: f64, lon: f64) -> Result<Weather, String> {
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}\
&current=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,wind_speed_10m,is_day\
&hourly=temperature_2m,weather_code,is_day\
&daily=weather_code,temperature_2m_max,temperature_2m_min\
&timezone=auto&forecast_days=7"
    );
    let body = http_get(&url)?;
    let j = json::parse(&body).ok_or("天气数据解析失败")?;

    let mut wx = parse_weather(&j)?;
    wx.aqi = fetch_aqi(lat, lon).ok();
    Ok(wx)
}

fn parse_weather(j: &Json) -> Result<Weather, String> {
    let cur = j.get("current").ok_or("缺少实时数据")?;
    let current = Current {
        temp: cur.get("temperature_2m").and_then(|v| v.f64()).ok_or("实时数据缺失")?,
        feels: cur.get("apparent_temperature").and_then(|v| v.f64()).ok_or("实时数据缺失")?,
        humidity: cur.get("relative_humidity_2m").and_then(|v| v.f64()).ok_or("实时数据缺失")?,
        wind: cur.get("wind_speed_10m").and_then(|v| v.f64()).ok_or("实时数据缺失")?,
        code: cur.get("weather_code").and_then(|v| v.f64()).ok_or("实时数据缺失")? as i32,
        is_day: cur.get("is_day").and_then(|v| v.f64()).ok_or("实时数据缺失")? > 0.5,
    };
    let now_prefix: String = cur.get("time").and_then(|v| v.str()).unwrap_or("").chars().take(13).collect();

    let hourly = j.get("hourly").ok_or("缺少逐小时数据")?;
    let h_times = hourly.get("time").and_then(|v| v.arr()).cloned().unwrap_or_default();

    let mut start = 0usize;
    for (i, t) in h_times.iter().enumerate() {
        if let Some(s) = t.str() {
            if s.chars().take(13).collect::<String>() >= now_prefix {
                start = i;
                break;
            }
        }
    }
    let mut hours = Vec::new();
    for i in start..h_times.len() {
        if hours.len() >= 6 {
            break;
        }
        let label = h_times[i]
            .str()
            .and_then(|s| s.split('T').nth(1))
            .map(|t| format!("{}时", t.chars().take(2).collect::<String>()))
            .unwrap_or_default();
        hours.push(Hour {
            label,
            temp: hourly.number_at("temperature_2m", i),
            code: hourly.number_at("weather_code", i).map(|v| v as i32),
            is_day: hourly.number_at("is_day", i).map(|v| v > 0.5),
        });
    }

    let daily = j.get("daily").ok_or("缺少逐日数据")?;
    let d_time = daily.get("time").and_then(|v| v.arr()).cloned().unwrap_or_default();

    let mut days = Vec::new();
    for i in 0..d_time.len() {
        if days.len() >= 5 {
            break;
        }
        days.push(Day {
            label: day_label(d_time[i].str().unwrap_or(""), i),
            code: daily.number_at("weather_code", i).map(|v| v as i32),
            tmax: daily.number_at("temperature_2m_max", i),
            tmin: daily.number_at("temperature_2m_min", i),
        });
    }

    Ok(Weather { current, hours, days, aqi: None, fahrenheit: false })
}

fn fetch_aqi(lat: f64, lon: f64) -> Result<f64, String> {
    let url = format!(
        "https://air-quality-api.open-meteo.com/v1/air-quality?latitude={lat}&longitude={lon}&current=us_aqi&timezone=auto"
    );
    let body = http_get(&url)?;
    let j = json::parse(&body).ok_or("空气质量解析失败")?;
    j.get("current")
        .and_then(|c| c.get("us_aqi"))
        .and_then(|v| v.f64())
        .ok_or_else(|| "缺少 AQI".to_string())
}

pub fn temp_str(v: f64) -> String {
    format!("{}°", v.round() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_samples_keep_their_time_slots() {
        let j = json::parse(r#"{
            "current":{"time":"2026-12-15T02:15","temperature_2m":10,"weather_code":1,
                "is_day":0,"apparent_temperature":9,"relative_humidity_2m":50,"wind_speed_10m":5},
            "hourly":{"time":["2026-12-15T01:00","2026-12-15T02:00","2026-12-15T03:00"],
                "temperature_2m":[10,null,30],"weather_code":[null,2,3],"is_day":[0,0,0]},
            "daily":{"time":["2026-12-15","2026-12-16"],"temperature_2m_max":[null,21]}
        }"#).unwrap();
        let wx = parse_weather(&j).unwrap();
        assert_eq!(wx.hours[0].temp, None);
        assert_eq!(wx.hours[0].code, Some(2));
        assert_eq!(wx.hours[1].label, "03时");
        assert_eq!(wx.hours[1].temp, Some(30.0));
        assert_eq!(wx.days[0].tmax, None);
        assert_eq!(wx.days[1].tmax, Some(21.0));
        let us = wx.for_display(true);
        assert!(us.fahrenheit);
        assert_eq!(us.current.temp, 50.0);
        assert_eq!(us.current.feels, 48.2);
        assert!((us.current.wind - 3.107).abs() < 0.001);
        assert_eq!(us.hours[0].temp, None);
        assert_eq!(us.hours[1].temp, Some(86.0));
        assert!((us.days[1].tmax.unwrap() - 69.8).abs() < 1e-9);
        assert_eq!(wx.for_display(false).current.temp, 10.0);
    }
}
