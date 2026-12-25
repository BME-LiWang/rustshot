# RustShot Optical Studio v1.0.1

[![CI](https://github.com/BME-LiWang/rustshot/actions/workflows/ci.yml/badge.svg)](https://github.com/BME-LiWang/rustshot/actions/workflows/ci.yml)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D6?style=flat-square&logo=windows)](https://github.com/BME-LiWang/rustshot/releases/latest)
[![Language](https://img.shields.io/badge/Built%20with-Pure%20Rust-F97316?style=flat-square&logo=rust)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/License-MIT-10B981?style=flat-square)](LICENSE)

轻量、极速、纯 Rust 原生构建的 Windows 全能截图工具。单文件 **`~5.3 MB`**（便携 ZIP 约 **`2.4 MB`**），零外部运行库（无需 Electron / Qt / WebView2 / `ffmpeg.exe`），全部高级功能永久本地免费、零付费墙、零联网遥测。

> **欢迎大家试用并提出改进意见！** 无论发现 Bug、觉得某个交互不够顺手，还是希望新增功能，都欢迎直接提交 [GitHub Issue](https://github.com/BME-LiWang/rustshot/issues/new/choose) 或 Pull Request。

---

## 界面与交互预览（1.5× HiDPI 实渲）

<p align="center">
  <img src="docs/assets/text_annotation_toolbar.png" alt="1.5x HiDPI 悬浮磨砂工具条与真字形字体下拉文字批注" width="92%" />
  <br />
  <sub>1.5× HiDPI 自由拖拽磨砂工具条 & 升级文字批注（粗体 / 斜体 / 描边 / 底色框 / 本机字体真实字形预览 / 自定义调色板）</sub>
</p>

| 18 套深/浅主题预设与外观定制 | 多服务商流式 AI & 中/英/日翻译设置 |
| :---: | :---: |
| <img src="docs/assets/studio_appearance_dark.png" alt="深色主题预设下拉" width="100%" /> | <img src="docs/assets/studio_ocr_ai_nord.png" alt="Nord 主题 OCR 与 AI 设置" width="100%" /> |

| ClearType 明室浅色历史归档（防误删确认） | 首次启动 4 步交互式使用引导（支持跳过） |
| :---: | :---: |
| <img src="docs/assets/studio_history_light.png" alt="浅色模式历史记录卡片" width="100%" /> | <img src="docs/assets/studio_onboarding.png" alt="4 步使用引导模态窗" width="100%" /> |

---

## 快速下载体验

1. 前往 **[Releases 最新版本](https://github.com/BME-LiWang/rustshot/releases/latest)** 下载 `RustShot_v1.0.1_Windows_x64.zip`（附 `SHA256SUMS.txt` 校验和，由 GitHub Actions 云端透明构建，可用 `Get-FileHash` 核验完整性）。
2. 解压后双击 **`RustShot.exe`** 即可运行（便携绿色版，所有配置与截图历史均自动保存在同级目录）。
3. 首次打开会展示 4 步交互式使用引导（支持随时点击右上角「跳过引导」）。

> **Windows SmartScreen 提示说明**：由于个人开源项目未购买商业代码签名证书，首次运行可能弹出「Windows 已保护你的电脑」，点击 **「更多信息」→「仍要运行」** 即可。

---

## 实测性能与稳定性基准

基于 Release 优化构建（`opt-level = 3`, `lto = "thin"`）在 Windows 11 2.5K 150% DPI 实机 `cargo test --release` 实测结果：

| 指标项 | 实测表现 | 说明 |
|---|---|---|
| 单文件可执行体积 | **`~5.3 MB`**（ZIP **`~2.4 MB`**） | 纯 Rust + Win32 + `tiny-skia` + Media Foundation，零外部运行时 |
| 双向 ZNCC 长截屏拼接 | **`6.42 ms / 帧`**（24 帧 `960×640 → 960×2944` 总耗时 `154 ms`） | 含顶/底固定栏自动去重与中缝擦除，等效 >150 FPS 拼接吞吐 |
| HiDPI 主界面整帧渲染 | **`7.64 ms / 帧`**（120 帧 `1280×820` @ 1.5× DPI） | 纯 CPU 抗锯齿矢量卡片 + GDI ClearType 合成，等效 ~130 FPS |
| GDI 句柄稳定性压测 | **`0` 泄漏**（连续重绘 120 帧跨 5 页 + 弹窗 `delta <= 0`） | `GetGuiResources(GR_GDIOBJECTS)` 自动化单测守护 |
| 历史归档并发背压 | 有界单工作队列（`sync_channel(8)`） | 高频连拍零线程堆积、单调序号防重名 |
| 自动化回归测试 | **24 / 24 通过**（含 GitHub Actions Windows CI） | 覆盖负数坐标副屏、跨多屏工具条钳制、贴图缩放 OCR、端点拖拽、MP4/GIF 编码等 |

---

## 核心亮点

- **智能取景与高分屏交互**
  - **UIA 控件级智能框选**：悬停自动吸附按钮、卡片、聊天气泡等子控件，滚轮自由切换父子层级。
  - **Per-Monitor-V2 HiDPI & 多屏适配**：在 2.5K/4K 150%/200% 及多显示器环境下工具条自动贴合当前物理屏边界，支持通过左侧 6 点手柄自由拖动。
  - **13×13 像素放大镜取色**：`Shift` 一键切换 `HEX / RGB`，`C` 键秒复制色号。
- **专业级批注与二次编辑**
  - **10 种矢量与像素工具**：矩形、椭圆、箭头、画笔、荧光笔、马赛克、高斯模糊、**离线智能擦除（Inpainting）**、步骤序号 `①②③`、所见即所得文字批注。
  - **矢量端点与角点二次调整**：画完箭头或矩形/椭圆/马赛克/模糊后自动亮出端点/角点圆柄，直接拖拽即可调整大小与方向（按住 `Shift` 支持 45° / 1:1 吸附），滚轮实时微调粗细。
  - **升级文字批注工具栏**：支持 **粗体 `B`**、**斜体 `I`**、**描边 `T`**、**底色框 `□`**、**本机系统字体真实字形预览下拉**、字号下拉与滚轮缩放、系统自定义调色板与 8 枚圆角快捷色块，支持双击重新编辑。
- **长截屏、贴图与原生录屏**
  - **双向防鬼影滚动长截屏 (`L`)**：手动滚动滚轮自由控制范围，采用双向 ZNCC 匹配、顶/底固定栏自动去重与中缝悬浮按钮擦除，深色主题同样无缝拼接。
  - **置顶贴图 (`P` / `F3`)**：支持**贴图直接划词复制文字**（后台离线字级 OCR）、按 `E` 原地二次标注、按 `B` 一键美化套壳、`Ctrl+T` 鼠标穿透模式、滚轮缩放与透明度调节。
  - **原生 H.264 MP4 / GIF 双格式录屏 (`G`)**：直接调用 Windows Media Foundation 编码 `.mp4`（零外部 `ffmpeg.exe`），同时支持轻量 `.gif` 导出与点击波纹特效。
  - **CleanShot X 风格一键套壳美化 (`B`)**：6 套渐变背景、多层柔和投影、自动深浅 macOS 风格标题栏与抗锯齿圆角。
- **离线 OCR、二维码与流式视觉 AI**
  - **100% 本地离线 OCR (`O` / `F4`)**：调用 Windows 原生 `Windows.Media.Ocr`（支持简体中文 / English / 日本語），断网可用。
  - **离线二维码解码 (`Q`)**：本地即时解码并复制链接/文本。
  - **0ms 流式视觉 AI (`A`)**：支持截屏翻译（`简体中文` / `English` / `日本語` / 自定义语言）、数学公式转 LaTeX、表格转 Markdown & CSV；内置 **11 家主流提供商目录**（OpenAI、Gemini、DeepSeek、通义千问、Kimi、智谱、OpenRouter、硅基流动、Groq、MiniMax、Ollama/本地服务）与自定义 API，支持**后台异步拉取模型列表**、自动继承 Windows 系统代理及纯文本本地模型 OCR 回退。
- **RustShot Optical Studio 主界面**
  - **18 套深/浅主题预设**：支持 `ClearType` 锐利渲染、对比度增强与 `13–16px` 界面字号调节。
  - **40 条本地截屏历史归档**：缩略图卡片支持重复制、重贴图、二次美化，删除与清空均带二次确认防误删。
  - **热键冲突检测与管理员提权**：自动检测被其他软件占用的全局热键并在快捷键中心标红提示；支持一键「以管理员身份重启」以捕获任务管理器等高权限窗口。

---

## 默认快捷键

| 功能 | 默认快捷键 | 说明 |
|---|---|---|
| 区域截图与标注 | `F1` | 框选、标注、美化、AI、贴图、保存 |
| 剪贴板贴图置顶 | `F3` | 将剪贴板图片悬浮置顶，支持划词复制 |
| 快速离线 OCR | `F4` | 框选后直接离线识字并复制 |
| 快速滚动长截屏 | `Ctrl+Shift+L` | 框选后手动滚轮自由长截屏 |
| 快速区域录屏 | `Ctrl+Shift+G` | 录制为原生 H.264 `.mp4` 或 `.gif` |
| 快速二维码识别 | `Ctrl+Shift+Q` | 框选后离线解析二维码 |

> 截屏取景/标注过程中支持单键快捷操作（免切换中英文输入法）：`1~9` 切换标注、`T` 文字、`L` 长截屏、`G` 录屏、`O` 离线 OCR、`Q` 扫码、`A` AI 菜单、`B` 美化、`P` 贴图、`S` 另存为、`Enter` 复制、`Esc` 取消、`Ctrl+Z / Ctrl+Y` 撤销重做。

---

## 从源码构建（Windows x64）

环境要求：Windows 10/11 + Rust 工具链（MSVC）+ Visual Studio C++ Build Tools。

```powershell
# 运行全部 24 项单元测试与 GDI 零泄漏 / 拼接基准
cargo test --release -- --nocapture

# 编译单文件 Release（输出至 target\release\rustshot.exe）
cargo build --release
```

---

## 欢迎提出改进意见与参与贡献

这是一个持续打磨中的开源项目，非常欢迎大家体验并提出任何建议：

- 🐛 **反馈问题**：遇到闪退、高分屏偏移或快捷键异常，请提交 [Bug 反馈](https://github.com/BME-LiWang/rustshot/issues/new?template=bug_report.yml)。
- 💡 **功能建议**：有好用的交互点子或新功能需求，请提交 [功能建议](https://github.com/BME-LiWang/rustshot/issues/new?template=feature_request.yml)。
- 🔧 **参与开发**：欢迎 Fork 后提交 Pull Request。

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
