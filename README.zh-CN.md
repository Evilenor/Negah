<div align="center">

<img src="assets/negah.png" width="112" alt="Negah 图标">

# Negah · نگاه

[English](README.md) · [فارسی](README.fa.md) · **简体中文** · [Español](README.es.md)

**注重隐私、速度快的 Windows 11 照片与视频查看器，使用 Rust 编写。**

### [⬇ 下载最新版本](https://github.com/Evilenor/Negah/releases/latest)

<img src="docs/media/demo.webp" width="900" alt="浏览、缩放、滤镜与 GIF 逐帧播放演示">

</div>

**Negah**（波斯语 **نگاه**，读作 *neh-GAH*）意为“看、目光”。

## 特点

- **隐私优先：** 不含任何网络代码，可执行文件不导入任何网络库；不记录打开过的文件，不生成崩溃转储。
- **支持众多格式：** 常见与新式图片格式、相机 RAW、SVG 以及数十种视频容器。
- **动图控制：** GIF、APNG、动态 WebP 可暂停并前后逐帧查看；短的无声视频同样支持（需要 FFmpeg）。
- **显示一致：** 无论大小都适应窗口，按 `1` 查看实际像素。
- **内置编辑：** 裁剪、拉直、调色、滤镜、修饰、涂画、调整大小。
- **小巧原生：** 单个约 9 MB 的可执行文件，使用 Direct2D 绘制，无 Electron、无 .NET、无后台服务。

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

## 从源码构建

```powershell
git clone https://github.com/Evilenor/Negah.git
cd Negah
cargo build --release
```

界面语言为英语。仅在 Windows 11 x64 上测试；不支持 Linux。许可证：[MIT](LICENSE)。
