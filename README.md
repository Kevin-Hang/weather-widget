# weather-widget

Rust 写的轻量天气桌面小组件，样式参考 MSN 天气。Windows 专用，单文件 exe，零第三方依赖。

- 贴在**桌面层**：浮在壁纸和桌面图标之上，任何应用窗口之下 —— 只有露出纯桌面时才看得见。
- **背景全透明**，没有窗口边框和底板。
- 文字颜色和字体随**当前桌面壁纸**自动调整（按 WCAG 对比度择优选白字或深字）。
- 可鼠标拖动、贴边吸附、位置记忆。
- 天气每 20 分钟自动更新，托盘图标随天气变化。
- 可选开机自启。

![platform](https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-blue)
![rust](https://img.shields.io/badge/rust-stable--x86__64--pc--windows--gnu-orange)
![deps](https://img.shields.io/badge/dependencies-0-brightgreen)
![license](https://img.shields.io/badge/license-Unlicense-lightgrey)

---

## 快速开始

### 直接用

把 `weather-widget.exe` 放到任意目录，双击运行。首次启动会按 IP 自动定位城市。

- 不需要安装，没有配置文件也能跑（配置会自动生成在 `%APPDATA%\WeatherWidget\config.ini`）。
- 不需要 .NET、VC++ 运行库或任何额外 DLL，只用系统自带的 `user32 / gdi32 / kernel32 / shell32 / advapi32 / winhttp`。
- 产物约 384 KB。

### 自己构建

需要 Rust 工具链 `stable-x86_64-pc-windows-gnu`（MinGW，无需 MSVC）：

```bash
rustup toolchain install stable-x86_64-pc-windows-gnu
cargo build --release
# 产物：target/x86_64-pc-windows-gnu/release/weather-widget.exe
```

`.cargo/config.toml` 已固定 target，并开启 `+crt-static` 与 `link-self-contained=yes`，保证产物是静态链接的单文件。

---

## 操作

| 操作 | 效果 |
| --- | --- |
| 左键按住拖动 | 移动组件；靠近屏幕边缘 14px 内自动贴边；松手后记住位置 |
| 双击 | 立即刷新天气 |
| 右键组件 / 托盘图标 | 弹出菜单 |

### 菜单项

| 菜单项 | 说明 |
| --- | --- |
| 立即刷新 | 重新拉取天气 |
| 切换城市… | 输入城市名（支持中文，如「苏州」「上海」），经地理编码解析后切换 |
| 使用华氏度 | 勾选后温度用 °F、风速用 mph |
| 开机自动启动 | 勾选/取消开机自启（写 `HKCU\...\CurrentVersion\Run`，仅当前用户，不需要管理员权限） |
| 退出 | 关闭组件并移除托盘图标 |

### 显示内容

- 城市名 + 上次更新时间
- 当前天气图标、当前温度、天气现象文字
- 体感温度、今日最高 / 最低
- 未来 6 小时逐小时预报
- 未来 5 天预报（最低 / 最高）
- 湿度、风速、空气质量（US AQI）

---

## 工作原理

### 透明窗口

`WS_EX_LAYERED` + 32bpp 预乘 ARGB DIB，用 `UpdateLayeredWindow` 推送像素。画布上先铺一层 alpha=1 的极淡底色，让整块区域可点击、可拖动，但视觉上完全透明。

### 桌面层定位

小组件要「在桌面之上、在所有应用窗口之下」，做法是 `desktop_anchor()`：

1. `EnumWindows` 收集所有可见窗口（排除自身）。
2. **从 Z 序最底端向上**遍历，找出「连续的一整块桌面类窗口」（`Progman` / `WorkerW` / `LockScreenBackstopFrame` / `ThumbnailDeviceHelperWnd` 等）中最高的那一个。
3. 遇到第一个非桌面类窗口就停，把小组件 `SetWindowPos` 插在锚点正上方。

这样必然盖过壁纸和图标，也必然低于任何应用窗口。`WM_WINDOWPOSCHANGING` 里用同一套逻辑拦截任何把组件提到应用窗口之上的请求；另有 2 秒定时器重申层级。

> 踩过的坑：不能直接取「Z 序最高的桌面类窗口」—— Shell 的背板类窗口本身可能排在应用窗口之上，插到它上面就等于插到了应用窗口上面。也不能用 `HWND_BOTTOM`，那样会被压到壁纸层以下直接消失。

### 自适应配色与字体

`theme.rs` 直接读取系统壁纸文件并离屏渲染到内存画布，**不读取任何窗口 DC 或屏幕 DC**（实测 `Progman` / `WorkerW` 的 DC 抓不到壁纸，屏幕 DC 会受应用窗口干扰）：

1. `SystemParametersInfoW(SPI_GETDESKWALLPAPER)` 取壁纸路径，注册表读 `WallpaperStyle`。
2. 按显示器矩形和样式（居中 / 平铺 / 拉伸 / 适应 / 填充 / 跨屏）计算目标矩形，`GdipDrawImageRectI` 画到离屏画布。
3. 统计组件所在区域的平均亮度、标准差、边缘能量、冷暖倾向。
4. 用 **WCAG 相对亮度公式**分别算白字和深字的对比度，取高者 —— 比固定亮度阈值稳，中等亮度的饱和色背景也不会误判。
5. 背景越杂乱，阴影/光晕越强；字体在 `Segoe UI Light / Semilight / Semibold` 之间切换，中文回落到微软雅黑（Segoe UI 无中文字形）。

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
| IP 自动定位 | `ip-api.com/json` |

网络层是手写的 WinHTTP 封装，JSON 是自写解析器 —— 整个工程 `Cargo.toml` 里没有任何依赖。

### 定时任务

| 定时器 | 周期 | 作用 |
| --- | --- | --- |
| 天气更新 | 20 分钟 | 拉取天气；失败后改为 2 分钟重试 |
| 背景重采样 | 60 秒 | 重新读壁纸、重算配色、重申桌面层 |
| 层级重申 | 2 秒 | 重新贴回桌面锚点 |
| 时间标签 | 30 秒 | 刷新「更新 HH:MM」 |

---

## 配置

`%APPDATA%\WeatherWidget\config.ini`，纯文本 `key=value`，删掉即恢复默认：

```ini
city=苏州
lat=31.2996
lon=120.5853
has_loc=1
fahrenheit=0
x=3180
y=120
has_pos=1
```

开机自启**不写在这里**，状态以注册表 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下的 `WeatherWidget` 值为准。exe 被挪到新位置后，下次启动会自动把注册表里的路径修正到新位置（不会替你偷偷开启自启）。

---

## 项目结构

```
src/
  main.rs       窗口、消息循环、拖动、菜单、托盘、定时器、桌面层级
  ffi.rs        Win32 / GDI / Shell / WinHTTP / 注册表 的手写声明
  gdiplus.rs    GDI+ 动态加载（LoadLibrary）与绘图封装
  render.rs     透明画布 + MSN 风格布局绘制 + 矢量天气图标
  theme.rs      壁纸采样、背景统计、配色与字体决策
  weather.rs    天气模型、接口请求、天气代码映射
  trayicon.rs   自绘托盘图标
  autostart.rs  开机自启（注册表 Run 键）
  net.rs        WinHTTP 请求
  json.rs       JSON 解析器
  config.rs     配置读写
```

约 3900 行 Rust，无 unsafe 之外的任何抽象层 —— 全部是直接对 Win32/GDI+ 的 FFI 调用。

---

## 调试

| 方式 | 用途 |
| --- | --- |
| `WEATHER_WIDGET_LOG=路径 weather-widget.exe` | 输出运行日志（桌面锚点、壁纸采样、天气结果等） |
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
