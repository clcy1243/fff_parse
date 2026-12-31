# FFF Viewer

**FFF Studio** 是 FFF Viewer 的图库与图像调整工作区。它可以读取 Hasselblad / Imacon Flextight 扫描仪生成的 3F（`.fff`），查看 FlexColor 编辑历史、调整色彩、分割胶片并导出 TIFF。应用使用 Rust 和 egui 构建。

[下载 v0.10.0 预发布版](https://github.com/clcy1243/fff_parse/releases/tag/v0.10.0) · [更新记录](CHANGELOG.md) · [操作手册](docs/studio-t92.md) · [兼容性回顾](docs/compatibility-history.md)

## 下载和首次打开

| 系统 | 发行文件 | 使用方式 |
| --- | --- | --- |
| Windows x64 | `FFF.Viewer-0.10.0-setup.exe` | 运行安装包。升级前先退出旧版 |
| macOS Apple Silicon | `FFF.Viewer-0.10.0.dmg` | 打开磁盘映像，将 FFF Viewer 拖到应用程序 |

安装包内有 15 份 ICC 配置和 123 份预设，中文字体随程序内嵌。Windows 安装包没有发布者签名，macOS 包未做 Developer ID 签名或公证。请从发布页下载并把 SHA-256 与同页的 `SHA256SUMS.txt` 核对。

```powershell
Get-FileHash .\FFF.Viewer-0.10.0-setup.exe -Algorithm SHA256
```

```sh
shasum -a 256 FFF.Viewer-0.10.0.dmg
```

1. 拖入一张扫描件或所在文件夹。双击缩略图进入编辑，用胶片带或左右键换片。按 Tab 收起或打开侧栏。
2. 需要重现扫描时的设置，请先查看“信息”里的编辑历史，选择目标记录。在 Windows 的 ICC 面板确认“使用 FlexColor 输出设置”。老版本保存的逐文件设置可能改变当前选择。
3. 在“色阶”切换输入与处理后分布。上面的黑白三角调输出，下面的三个手柄调输入。黑点、中性灰和白点可从画面取样。
4. 在“曲线”编辑 RGB 总曲线或 R、G、B、C、M、Y 分曲线。点击加点，拖动或输入 X/Y，右键删除内点。Ctrl+Tab 切换手柄或节点，方向键微调。按 Esc 解除选择。
5. “色彩”提供胶片模式、饱和度、色温、色调与六色校正。“细节”提供锐化和除尘。按住“看原图”对比当前预设的调整前画面。可撤销和重做。
6. 单张导出应用当前调整。勾选跟随输出并保留内嵌校正时，可按原设置选择 RGB 8/16 位、灰度 8/16 位、二值或 CMYK 8 位。分割面板支持多个可旋转裁切区域和自定义文件名。

**批量导出会处理整个目录，包括筛选隐藏的图像。** 跟随 FlexColor 且未手调内嵌校正时，每张使用各自当前的内嵌历史。手调或选外部预设后，当前设置用于整批。要保留逐张不同的本机调整，请分别导出。

## 文件与配置

查看器只读打开原始 FFF。调整和裁切保存在本机，移动或改名会改变逐文件设置的匹配。升级前可备份下表中的配置和调整文件。切换底片后，已保存的值仍在，撤销栈会重建。

| 相对用户主目录的路径 | 内容 |
| --- | --- |
| `fff_parse/config/settings.xml` | 界面语言、收藏夹、线程数和直方图显示方式 |
| `fff_parse/sidecar/{hash}.xml` | 每张底片的调整和分割参数 |
| `fff_parse/logs/` | 运行日志，可能含本机路径，分享前请检查 |

## 与 FlexColor 的对照范围

Windows 的扫描兼容路径读取未压缩扫描主图，按 14 位码值处理。曲线、颜色校正、明度、锐化和输出转换有各自的顺序。ICC 面板里的转换会影响像素，嵌入决定随文件保存的色彩描述。系统中须有对应的具名 ICC 配置，程序目录的配置列表与 Windows ICM 系统目录是两个来源。macOS 默认使用常规颜色处理路径。

| Windows 开发期参考集 | 实际比较对象 | 结果 |
| --- | --- | --- |
| [T84–T88](docs/flexcolor-viewer-validation.md) | 855 个导出任务 | 1,508,476,936 个主图像素，差异为 0 |
| [T89–T90](docs/flexcolor-display-validation.md) | 57 个端点、顺序及分辨率任务 | 224,120,230 个主图像素，差异为 0 |
| [T91](docs/flexcolor-display-validation.md#t91-屏幕预览) | 固定视口下 5 份原版预览缓冲区与查看器纹理 | 1,526,860 个像素，差异为 0 |

912 个 TIFF 任务包含参数变体、重放和用于修正算法的用例。比较按解码后的原生通道进行，未要求 TIFF 封装、私有标签或嵌入的 ICC 文件逐字节相同。测试使用的 FlexColor 安装目录版本为 4.8.9.1，程序和处理库的文件版本为 4.8.9.0。

### 已知限制

- 屏幕比较覆盖固定的 Windows 色彩环境和两种显示比例。预览纹理长边上限为 4096 像素，大图最高分辨率细节请检查导出的 TIFF。
- 扫描头分辨率会影响除尘。部分测试仅改写副本的扫描头字段，未进行相应硬件重扫。非标准横向缩进曲线可能受批次顺序影响。
- 尚未逐项核对自动取点、全部缩放比例、手动分割路径及其他显示器配置。已测设置未能独立确认彩色降噪等字段的效果。黑白负片处理模式的结果也不能推广到所有原生黑白胶片。
- Windows ICM 的数值结果不适用于 macOS。相机 RAW、其他固件的私有字段及任意压缩格式均不在本轮验证范围。

## 构建与测试

使用 Rust stable。Windows 需要 MSVC 构建工具，macOS 需要 Xcode 命令行工具。在仓库根目录运行以下命令。

```sh
cargo run --release --locked --bin fff_viewer -- "scan.fff"
cargo run --release --locked --bin parse_test -- "scan.fff"
cargo test --locked --all-targets
```

Windows 另有两个默认跳过的测试，需在仓库外准备副本和新的输出目录。详见[界面与导出测试](docs/studio-t92.md)和[预览对照方法](docs/flexcolor-display-validation.md)。

Windows 上可直接按当前内嵌历史生成全分辨率 TIFF。命令行不读取界面手调覆盖，已有目标文件会被拒绝。批次中的输入输出按对传入，顺序会保留。

```powershell
cargo build --release --locked --bin fff_viewer
.\target\release\fff_viewer.exe --flex-export .\input.fff .\new.tif
.\target\release\fff_viewer.exe --flex-export-batch .\a.fff .\a-new.tif .\b.fff .\b-new.tif
```

打包版本由 `Cargo.toml` 提供。Windows 安装 Inno Setup 6 后，用 PowerShell 7 运行 `./scripts/build-windows.ps1`。macOS 运行 `bash scripts/build-macos.sh`。产物在 `dist/`。

## 开发资料

- [文件解析](src/tiff.rs) · [FlexColor 历史](src/flexcolor) · [扫描处理与写出](src/color/flex/native.rs) · [直方图和曲线](src/viewer/graphs.rs)
- [68 个顶层参数的对照](docs/flexcolor-adjustment-matrix.md) · [原版运行时观测](docs/flexcolor-export-validation.md) · [逐任务明细](docs/flexcolor-viewer-validation.csv)
- [旧版实现与公式](https://github.com/clcy1243/fff_parse/blob/v0.9.0/README.md)供历史对照。原有静态分析记录也保留在 [研究笔记](docs/flexcolor-reverse-engineering.md) 中。

## 许可

项目代码沿用 MIT 声明。内嵌 Noto Sans SC 字体采用 [SIL Open Font License](assets/fonts/OFL.txt)。第三方配置和资源的权利归各自权利人。
