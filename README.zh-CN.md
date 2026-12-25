<div align="center">

<img src="assets/negah.png" width="112" alt="Negah 图标">

# Negah · نگاه

[English](README.md) · [فارسی](README.fa.md) · **简体中文** · [Español](README.es.md)

**注重隐私、即开即看的 Windows “照片”替代品，纯 Rust 编写。**

适用于 Windows 11 的照片与视频查看和编辑工具。[♥ 支持项目](https://the-evilenor.vercel.app/support)

[![Build](https://img.shields.io/github/actions/workflow/status/Evilenor/Negah/build.yml?branch=main&style=flat-square&label=build)](https://github.com/Evilenor/Negah/actions/workflows/build.yml)
[![Donate](https://img.shields.io/badge/%E2%99%A5%20donate-keep%20it%20free-ff4d6d?style=flat-square)](https://the-evilenor.vercel.app/support)

### [⬇ 下载最新版本](https://github.com/Evilenor/Negah/releases/latest)

<img src="docs/media/demo.webp" width="900" alt="浏览、缩放、滤镜与 GIF 逐帧播放演示">

</div>

**Negah**（波斯语 **نگاه**，读作 *neh-GAH*）意为“看、目光”。

## 特点

- **隐私优先：** 不发送任何关于你或你文件的信息，只有当你点击 **Check for updates** 时才会联网；不记录打开过的文件，不生成崩溃转储。
- **支持众多格式：** 常见与新式图片格式、相机 RAW、SVG 以及数十种视频容器。
- **动图控制：** GIF、APNG、动态 WebP 可暂停并前后逐帧查看；短的无声视频同样支持（需要 FFmpeg）。
- **显示一致：** 无论大小都适应窗口，按 `1` 查看实际像素。
- **内置编辑：** 裁剪、拉直、调色、滤镜、修饰、涂画、调整大小。
- **即开即看：** 原生可执行文件不到 10 MB（下载约 4 MB），预先解码相邻图片，方向键翻页无需等待。
- **纯 Rust：** 查看器和资源管理器预览组件完全用 Rust 编写，无 Electron、无 .NET、无后台服务。
- **可替代“照片”应用：** 日常查看、幻灯片、裁剪、调色、滤镜、标注、调整大小和打印都能完成；不提供照片库、云同步、AI 生成工具或视频剪辑。

| 浏览 | 编辑 |
|---|---|
| ![深色主题](docs/media/main.webp) | ![滤镜面板](docs/media/edit.webp) |

## 安装

1. 从 [Releases](https://github.com/Evilenor/Negah/releases/latest) 下载 `Negah-<版本>-windows-x64.zip`。
2. 解压到一个长期保留的文件夹。
3. 运行 `negah.exe`；在 **⋯ → Settings → Set as default** 中设为默认应用。

程序尚未进行代码签名，SmartScreen 可能会提示。请先用 `SHA256SUMS.txt` 校验下载文件，再选择 **More info → Run anyway**。

可选（推荐）安装 FFmpeg，以支持 AC3/DTS、ProRes、FLV 等：

```powershell
winget install --id Gyan.FFmpeg -e
```

## 常用快捷键

`← →` 上一个/下一个（动图暂停时为逐帧） · `Space` 播放/暂停 · `,` `.` 逐帧 · `0` 适应窗口 · `1` 实际大小 · `F11` 全屏 · `E` 编辑 · `I` 信息

## 隐私

“Maximum privacy” 模式会移除打印、分享、复制等命令，阻止屏幕截图和录屏捕获窗口，并清除保存副本中的位置与相机信息。Windows 自身留下的痕迹不在应用控制范围内。详见 [PRIVACY.md](PRIVACY.md)。

## 更新与支持

打开 **⋯ → About Negah**（或按 F1），点击 **Check for updates** 检查新版本。不会自动下载或安装任何内容。

Negah 免费且开源。如果它对你有帮助，欢迎在[支持页面](https://the-evilenor.vercel.app/support)用加密货币或任意货币赞助，或点击标题栏中的爱心。

## 从源码构建

```powershell
git clone https://github.com/Evilenor/Negah.git
cd Negah
cargo build --release
```

界面语言为英语。仅在 Windows 11 x64 上测试；不支持 Linux。许可证：[MIT](LICENSE)。
