> [!IMPORTANT]
> **2027年1月2日：** 伊朗今天开战了。如果我们没有发布新的更新，很可能是我的网络被切断了，或者我无法上网。项目并没有被放弃。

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

- **隐私优先：** 不发送任何关于你或你文件的信息，只有当你检查更新或同意安装更新时才会联网；不记录打开过的文件，不生成崩溃转储。续播只保存加密的文件指纹和时间点，不含文件名，可随时关闭。
- **支持众多格式：** 常见与新式图片格式、相机 RAW、SVG 以及数十种视频容器。
- **完整的视频播放器：** 支持内嵌和外挂字幕（任意语言），字体、字号和颜色由你决定；视频从上次停下的位置继续播放，全屏时用方向键快退快进。有人走过来？全屏右上角藏着一个按钮：鼠标移过去点一下，一切立即关闭。左上角是工具栏：设置、字幕外观、打开文件、填满屏幕（Z）、暂停并最小化（B）。
- **动图控制：** GIF、APNG、动态 WebP 可暂停并前后逐帧查看；短的无声视频同样支持（需要 FFmpeg）。
- **显示一致：** 无论大小都适应窗口，按 `1` 查看实际像素。
- **真正的内置编辑器：** 一键增强、移除物体、污点修复、调色、滤镜、裁剪、标注与调整大小，全部在本机以纯 Rust 处理。
- **即开即看：** 原生可执行文件不到 10 MB（下载约 4 MB），预先解码相邻图片，方向键翻页无需等待。
- **纯 Rust：** 查看器和资源管理器预览组件完全用 Rust 编写，无 Electron、无 .NET、无后台服务。
- **可替代“照片”应用：** 日常查看、幻灯片、裁剪、调色、滤镜、标注、调整大小和打印都能完成；不提供照片库、云同步、AI 生成工具或视频剪辑。

| 浏览 | 编辑 |
|---|---|
| ![深色主题](docs/media/main.webp) | ![滤镜面板](docs/media/edit.webp) |

## 内置编辑器

在任意照片上按 **E**。以下所有处理都**在你的电脑上以纯 Rust 完成**：无云端、无账号、无上传。编辑时实时预览，保存时按原始分辨率渲染。

### 一键增强（Enhance）

![发雾的日落照片在一键增强前后的对比](docs/media/enhance.webp)

发灰、发雾的照片一键找回层次。Enhance 会设定黑白场、温和校正偏色、提亮中间调、增强局部对比度与锐度，并让黯淡的色彩更鲜活，深色背景依然保持深色。它不是 AI 模型，不会凭空生成细节。可随时 **Undo**，或按住 **Compare** 查看原图。

### 移除物体与污点修复

![雾中森林上的热气球在移除前后的对比](docs/media/remove.webp)

涂抹不想要的物体，Negah 会用周围内容重建该区域：多尺度 PatchMatch（Barnes 等）配合一致性图块投票（Wexler 等），全部用 Rust 从零实现。小瑕疵用 **Spot heal** 点一下即可。强烈的规则纹理（如条纹状水面倒影）可能仍会留下痕迹。

### 其他工具

| 工具 | 功能 |
|---|---|
| **光线与色彩** | 曝光、亮度、对比度、高光、阴影、饱和度、色温、色调、暗角 |
| **滤镜** | Vivid、Warm、Cool、Soft、Mono、Noir、Sepia，强度可调 |
| **裁剪** | 自由或固定比例，最多 45° 拉直，旋转与翻转 |
| **标注** | 六色画笔与荧光笔 |
| **调整大小与导出** | Lanczos 重采样；JPEG、PNG、无损 WebP、BMP、TIFF，并预估文件大小 |
| **安心编辑** | 撤销与重做、按住对比原图、另存为新文件 |

后续版本将带来更多编辑工具与改进，欢迎在 [Issues](https://github.com/Evilenor/Negah/issues) 提出建议。

## 安装

1. 从 [Releases](https://github.com/Evilenor/Negah/releases/latest) 下载 `Negah-<版本>-windows-x64.zip`。
2. 解压到一个长期保留的文件夹。
3. 运行 `negah.exe`：首次打开的欢迎页可直接设为默认应用并选择外观（之后也可在 **⋯ → Settings → Set as default** 设置）。 Negah 还会在资源管理器右键菜单中添加 **Open with Negah** 和 **Open privately with Negah**(选中多个文件即可组成一个播放列表),可在 **Settings → Windows** 中分别开关，并选择用于照片、视频或两者。在 Windows 11 默认菜单中,它们位于 **Show more options** 下。

程序带有 The Evilenor 的代码签名和时间戳。该证书是自签名的，Windows 不认识此发布者，SmartScreen 仍可能提示。请先用 `SHA256SUMS.txt` 校验下载文件，再选择 **More info → Run anyway**。查看签名者请运行 `(Get-AuthenticodeSignature .\negah.exe).SignerCertificate.Thumbprint`，结果应为 `EB74387CDDAA66B1AD330F219F523C8F09ED5009`。

可选（推荐）安装 FFmpeg，以支持 AC3/DTS、ProRes、FLV 等：

```powershell
winget install --id Gyan.FFmpeg -e
```

## 常用快捷键

`← →` 上一个/下一个（动图暂停时为逐帧） · `Space` 播放/暂停 · `,` `.` 逐帧 · `0` 适应窗口 · `1` 实际大小 · `F11` 全屏 · `E` 编辑 · `I` 信息 · `C` 字幕开关 · `[` `]` 字幕时间微调 · 全屏视频中 `← →` 快退/快进

## 隐私

“Maximum privacy” 模式会移除打印、分享、复制等命令，阻止屏幕截图和录屏捕获窗口，并清除保存副本中的位置与相机信息。Windows 自身留下的痕迹不在应用控制范围内。详见 [PRIVACY.md](PRIVACY.md)。

## 更新与支持

打开 **⋯ → About Negah**（或按 F1），点击 **Check for updates** 检查新版本。如有新版本，Negah 会先征求同意；点击 **Update now** 后下载、验证签名并安装，重启即可完成。未经同意不会下载任何内容。

Negah 免费且开源。如果它对你有帮助，欢迎在[支持页面](https://the-evilenor.vercel.app/support)用加密货币或任意货币赞助，或点击标题栏中的爱心。

## 从源码构建

```powershell
git clone https://github.com/Evilenor/Negah.git
cd Negah
cargo build --release
```

界面语言为英语。仅在 Windows 11 x64 上测试；不支持 Linux。许可证：[MIT](LICENSE)。
