# 性能监视器（lukit-plugin-monitor）

对标 **TrafficMonitor** 的 [Lukit](https://github.com/taolito/lukit) 跨平台系统性能监视器插件，基于 `@taolito/lukit-plugin-sdk@^0.2.21` 与 **Rust 原生 Sidecar + `tiny-skia` 矢量渲染** 混合架构打造。

## 架构特点

- **常驻 0 WebView，极低开销**：后台常驻态仅运行单个 Rust Sidecar 进程，桌面悬浮窗与任务栏贴合条在 Windows 上由 Rust + `tiny-skia` 直接绘制到 Win32 分层窗口（关闭 Lukit 主面板后不保留任何 WebView 实例，且停止进程扫描与 stdout 推送；CJK 字体按需懒加载）。macOS / Linux 当前为无头采集常驻模式。
- **完整对标 TrafficMonitor**：实时上下行网速、CPU 总占用与分核负载、内存/交换区、磁盘读写、硬件温度传感器（提权支持）、Top 进程资源排行、今日/近 31 天历史流量统计与超阈值系统通知。
- **丝滑桌面交互**：支持三种悬浮窗布局（紧凑 2×2 / 详细 4 行 / 横向单行）、位置持久化、鼠标穿透与按住 `Ctrl` 临时交互、全屏应用自动避让、随 Lukit 自动拉起及宿主托盘快捷子菜单联动。
- **Fluent 2 详情工作台**：主面板与独立设置页严格遵循 Lukit Fluent 2 Mica 视觉体系，自动同步宿主深浅色主题与顶部搜索框输入过滤。

## 目录结构

```text
lukit-plugin-monitor/
├── public/
│   ├── manifest.json          # Lukit v0.2.21 插件清单（多平台 sidecar + autostart）
│   ├── icon.svg               # 插件图标
│   ├── bin/                   # 各平台编译后的 Rust Sidecar 二进制
│   └── screenshots/           # 压缩后的 1280×800 WebP 介绍截图
├── sidecar/                   # Rust 共享采集 + tiny-skia 绘制 + 平台薄壳
├── src/
│   ├── main.tsx               # Fluent 2 监控主面板（总览 / 进程 / 流量 / 悬浮与托盘）
│   ├── settings.tsx           # Fluent 2 独立设置页
│   ├── components/            # SparklineChart / WinToggleSwitch / FluentSelect
│   ├── sdk.ts                 # @taolito/lukit-plugin-sdk 封装
│   └── styles.css             # Fluent 2 Dark Mica / Light Frost 样式系统
└── scripts/
    ├── build-sidecar.mjs      # 本机 Rust Sidecar 编译脚本
    └── pack.mjs               # 生成可安装插件 zip 包与 SHA-256
```

## 本地开发与打包

```bash
# 1. 安装前端依赖
npm install

# 2. 编译当前平台的 Rust Sidecar 到 public/bin/
npm run build:sidecar

# 3. 构建前端并打包为可安装插件包（输出至 release/lukit-plugin-monitor-v0.1.21.zip）
npm run pack
```

## 宿主版本要求

需 **Lukit >= 0.2.21**（支持 `sidecar.singleton` / `sidecar.entries` / `autostart.mode: "sidecar"` / 反向 RPC `lukit:host-call` 与系统事件推送）。
