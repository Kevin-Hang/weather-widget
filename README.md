# weather-widget

Rust 写的轻量天气桌面小组件，样式参考 MSN 天气。Windows 专用，单文件 exe，零第三方依赖。

- 贴在**桌面层**：浮在壁纸和桌面图标之上，任何应用窗口之下 —— 只有露出纯桌面时才看得见。
- 使用随壁纸变化的半透明磨砂底板和浅色文字，在明暗交错的照片上也能看清预报。
- 拖动四角等比缩放，拖动中间移动，支持贴边吸附并记住位置和大小。
- 天气每 20 分钟自动更新，托盘图标随天气变化。
- 可选开机自启。

![platform](https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-blue)
![rust](https://img.shields.io/badge/rust-stable--x86__64--pc--windows--gnu-orange)
![deps](https://img.shields.io/badge/dependencies-0-brightgreen)
![license](https://img.shields.io/badge/license-Unlicense-lightgrey)

---

## 快速开始

### 直接用

从 [最新版发布页](https://github.com/Kevin-Hang/weather-widget/releases/latest) 下载文件名带版本号的 Windows x64 单文件程序，放到任意目录，双击运行。首次启动会按 IP 自动定位城市。

- 不需要安装，没有配置文件也能跑（配置会自动生成在 `%APPDATA%\WeatherWidget\config.ini`）。
- 不需要 .NET、VC++ 运行库或任何额外 DLL，只用系统自带的 `user32 / gdi32 / kernel32 / shell32 / advapi32 / winhttp`。
- 产物约 420 KB。

### 自己构建

需要 Rust 工具链 `stable-x86_64-pc-windows-gnu`（MinGW，无需 MSVC）：

```bash
rustup toolchain install stable-x86_64-pc-windows-gnu
cargo +stable-x86_64-pc-windows-gnu build --release --locked
# 产物：target/x86_64-pc-windows-gnu/release/weather-widget.exe
```

`.cargo/config.toml` 已固定 target，并开启 `+crt-static` 与 `link-self-contained=yes`，保证产物是静态链接的单文件。

---

## 操作

| 操作 | 效果 |
| --- | --- |
| 点击顶部城市标签 / `<` `>` | 平滑切换已保存城市的天气（最多维护 8 个城市，后台预加载缓存） |
| 鼠标滚轮 | 每格切换一个城市，连续滚动可跨多个城市，触控板的细小滚动会累积 |
| 点击顶部 `+` 按钮 | 输入城市/地区名，解析后加入列表并切换过去 |
| 右键 / 中键顶部城市标签 | 快捷移除对应城市（至少保留 1 个） |
| 左键拖动任意一角 | 等比缩放，松手后记住大小。右下角有两条斜线提示 |
| 左键拖动其他区域 | 移动组件，靠近屏幕边缘 14px 内自动贴边，松手后记住位置 |
| 双击组件主体 | 立即刷新全部已保存城市的天气 |
| 右键组件 / 托盘图标 | 弹出菜单 |

### 菜单项

| 菜单项 | 说明 |
| --- | --- |
| 立即刷新 | 重新拉取全部已保存城市的天气 |
| 添加城市… | 输入城市名（支持中文，如「苏州」「上海」「东京」），经地理编码解析后添加并切换 |
| 城市列表 | 查看、切换已保存城市，或移除当前城市 |
| 恢复原始大小 (100%) | 回到原来的 372 × 524 逻辑像素，受屏幕可用空间限制 |
| 使用华氏度 | 即时换算温度和风速（°F、mph），添加城市和天气刷新可继续进行 |
| 开机自动启动 | 勾选/取消开机自启（写 `HKCU\...\CurrentVersion\Run`，仅当前用户，不需要管理员权限） |
| 退出 | 关闭组件并移除托盘图标 |

### 显示内容

- 城市名 + 最后一次成功获取天气的本地时间，刷新失败时保留原时间并提示
- 当前天气图标、当前温度、天气现象文字
- 体感温度、今日最高 / 最低
- 未来 6 小时逐小时预报
- 未来 5 天预报（最低 / 最高，温度条共用五天的最低到最高温度刻度）
- 湿度、风速、空气质量（US AQI）

---

## 工作原理

### 分层窗口

`WS_EX_LAYERED` + 32bpp 预乘 ARGB DIB，用 `UpdateLayeredWindow` 推送像素。将文字和图标绘制到透明画布，再与带圆角的磨砂底板合成。

### 桌面层定位

程序枚举可见窗口，过滤已最小化、被 DWM 隐藏及不与组件相交的窗口。桌面露出时组件临时置顶，有应用遮挡时会降到遮挡应用下方。连续三次检测一致才切换，以减少 Win+D 动画期间的闪烁。

层级恢复和移动复用已预乘的画布。缩放时按新尺寸重新绘制文字和图标，复用壁纸颜色网格，松手后重新采样。

### 半透明磨砂底板

读取 Windows 当前壁纸文件，按显示器尺寸和壁纸铺放方式绘制组件下方的区域。将这块区域缩小到 48 × 68 的颜色网格，做三轮水平和垂直模糊，再平滑放大，叠加深色调和高光。文字保持浅色，避免同一列预报在明暗交界处突然换色。

这是基于静态壁纸的磨砂模拟。动态壁纸、桌面图标和应用窗口不参与模糊。无法读取壁纸时使用蓝灰色底板。

### 托盘图标

`trayicon.rs` 用 GDI+ 矢量绘制圆角渐变徽标 + 天气符号，输出 32bpp ARGB DIB，经 `CreateIconIndirect` 转成 HICON。不依赖任何 `.ico` 资源文件。

共 10 种：晴、晴夜、晴间多云、夜间多云、阴、雾、毛毛雨、雨、雪、雷暴。天气数据更新后用 `NIM_MODIFY` 刷新，窗口类图标复用同一套。

### 数据源

全部免密钥：

| 用途 | 接口 |
| --- | --- |
| 天气（实时 / 逐小时 / 逐日） | `api.open-meteo.com/v1/forecast` |
| 空气质量 | `air-quality-api.open-meteo.com/v1/air-quality` |
| 城市地理编码 | `geocoding-api.open-meteo.com/v1/search`（`language=zh`） |
| IP 自动定位 | `https://ipwho.is/` |

网络层是手写的 WinHTTP 封装，JSON 是自写解析器 —— 整个工程 `Cargo.toml` 里没有任何依赖。

### 定时任务

| 定时器 | 周期 | 作用 |
| --- | --- | --- |
| 天气更新 | 20 分钟 | 拉取天气；失败后改为 2 分钟重试 |
| 背景重采样 | 60 秒 | 重新读壁纸、更新磨砂底板 |
| 层级检查 | 50 毫秒 | 检查遮挡并按需调整层级，复用缓存画布 |
| 窗口自检 | 1 秒 | 还原意外隐藏或最小化的窗口 |

---

## 配置

`%APPDATA%\WeatherWidget\config.ini`，纯文本 `key=value`，删掉即恢复默认：

```ini
city=苏州
lat=31.2996
lon=120.5853
has_loc=1
active_city=0
location=31.2996,120.5853,苏州
location=31.2304,121.4737,上海
fahrenheit=0
x=3180
y=120
has_pos=1
zoom=85
```

自动读取旧版单城市配置和多城市试用版的 `location0_name`、`location0_lat`、`location0_lon` 等字段。下次保存时会写入 `location=` 列表，并记住当前城市。已有 8 个或更多地点时，组件会保留已有列表，提示先移除地点再添加。

组件默认按原始宽高的 85% 显示。`zoom` 是相对于系统 DPI 的百分比，可在 70% 到 150% 间调节。可用桌面空间不足时会限制放大比例。

开机自启**不写在这里**，状态以注册表 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下的 `WeatherWidget` 值为准。exe 被挪到新位置后，下次启动会自动把注册表里的路径修正到新位置（不会替你偷偷开启自启）。

---

## 项目结构

```
src/
  main.rs       窗口、消息循环、拖动、菜单、托盘、定时器、桌面层级
  sizing.rs     缩放比例、四角判定及拖动尺寸计算
  ffi.rs        Win32 / GDI / Shell / WinHTTP / 注册表 的手写声明
  gdiplus.rs    GDI+ 动态加载（LoadLibrary）与绘图封装
  render.rs     透明画布 + MSN 风格布局绘制 + 矢量天气图标
  theme.rs      壁纸采样、模糊与字体选择
  weather.rs    天气模型、接口请求、天气代码映射
  trayicon.rs   自绘托盘图标
  autostart.rs  开机自启（注册表 Run 键）
  net.rs        WinHTTP 请求
  json.rs       JSON 解析器
  config.rs     配置读写
```

窗口状态由 UI 线程持有，后台请求通过 Rust 通道返回结果。

---

## 持续集成

推送到 main 或手动触发 Actions 时，使用完整的 Rust 1.100.1 GNU 工具链运行测试和构建。CI 检查窗口枚举输出，并在隔离配置下运行窗口 10 秒，确认消息循环和分层画布可用。仅 v 开头的标签触发发布。

## 调试

| 方式 | 用途 |
| --- | --- |
| `WEATHER_WIDGET_LOG=路径 weather-widget.exe` | 输出运行日志（窗口层级、壁纸采样、网络错误等） |
| `weather-widget.exe --dump-icons <目录> [尺寸]` | 导出全部 10 种托盘图标为 BMP（默认 128px） |
| `weather-widget.exe --autostart 1\|0` | 命令行开关开机自启，不启动界面 |

---

## 已知限制

- 仅支持 Windows 10 / 11 x64。
- 有应用窗口盖住桌面时组件不可见 —— 这是设计行为，不是 bug。
- 需要联网；离线时保留上次数据并显示错误提示，2 分钟后重试。
- 壁纸为纯色或幻灯片切换时，配色采样会有短暂延迟（最多 60 秒）。
- 切换显示器或改分辨率后，组件会被自动夹回所在显示器的工作区。

---

## 许可

[Unlicense](LICENSE) —— 公共领域奉献，**没有任何限制**。

可以自由复制、修改、发布、编译、出售或分发本软件，源码或二进制形式均可，商用或非商用均可，无需署名、无需保留许可声明、无需附带任何条件。软件按「原样」提供，不含任何担保。

> 说明：不加许可文件时，GitHub 上的公开仓库默认是「保留所有权利」，并不等于开源。想换成更常见的宽松许可，可改用 [MIT](https://opensource.org/license/mit)（仅要求保留版权声明）或 [CC0-1.0](https://creativecommons.org/publicdomain/zero/1.0/)（另一种公共领域声明，法律文本更正式）。
