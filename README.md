# spark233

spark233 是基于 Rust 和 GPUI Kit 的 Windows x64 工具箱，集成应用启动器、剪贴板历史、截图与 OCR、便签、离线词典和翻译。

本仓库从 Pane 的 Rust 版本独立导入，包含基线提交及导入时工作区中的 spark233 改动。 [导入基线](https://github.com/bhwa233/Pane/tree/583e371b1ddab05f0b9a8ca83c6222b14799ca04) · [Pane 上游](https://github.com/LBEILC/Pane)

当前产品范围以源码中的入口为准。外部插件的安装、执行与 RPC 运行时仅在测试构建中启用，正式构建保留清单、权限及设置同步支持，尚未提供插件运行入口。鼠标手势已取消，历史迁移文档中的相关计划不代表当前能力。开发与验收状态见 [开发清单](docs/rust-workspace-clippy-todo.md)。

## 构建和运行

安装 Rustup、PowerShell 7、Visual Studio C++ 桌面开发组件和 Windows SDK。在 x64 Visual Studio Developer PowerShell 中，从仓库根目录执行以下命令。Rustup 会读取项目的工具链锁定文件。

```powershell
cargo build --workspace --release --locked
cargo test --workspace --locked
cargo fmt --all --check
cargo lint
./scripts/build-native.ps1
Copy-Item ./out/native-payload/Pane.Native.dll ./target/release/
./src/Pane.Capture/build.ps1 -StageDirectory ./target/release/NativeCapture
./target/release/spark233.exe
```

根 Cargo 工作区包含主程序和独立截图工具，共用 Rust 1.100.1、锁文件及 `target` 目录。根发布配置统一使用 Thin LTO。截图构建脚本负责将 `ScreenCapture.exe` 和许可文件放入 `NativeCapture`，便携包仍需完整的原生组件暂存目录。`cargo metadata --no-deps --format-version 1 --locked` 可查看当前产物目录，打包脚本也据此定位，支持已有的 `CARGO_TARGET_DIR` 配置。

用 `Alt+Space` 打开启动器，`Alt+V` 打开剪贴板历史。托盘菜单提供其他功能入口。 [快捷键和数据目录](src/Pane.Rust/README.md)

## 安装包

独立安装 EXE 使用 .NET 10 SDK 和 NativeAOT。将 x64 截图、OCR、流量服务及词典载荷准备到 `out/native-payload` 后，在同一开发者 PowerShell 执行以下命令。

```powershell
./scripts/package-rust-setup.ps1 -NativePayloadRoot ./out/native-payload
```

正式发布使用 `./scripts/package-rust-setup.ps1 -NativePayloadRoot ./out/native-payload -Release`，脚本按香港日期和已有标签计算版本号，并输出 `spark233-setup-<版本>.exe`。一般打包沿用 `src/Pane.Rust/release-version.txt`。更新器读取稳定 `spark233-v*` 标签并校验安装 EXE 的 SHA-256。 [载荷目录、便携包与发布步骤](src/Pane.Rust/README.md#package)

## 同步和许可

同步 Worker 及 D1 迁移位于 `cloud-sync/`。客户端默认配对站点为 `https://own.bhwa233.com`。自行部署需填写对应环境的数据库 ID 并配置配对密钥。 [同步 Worker 文档](cloud-sync/README.md)

项目沿用 Pane 的 GPL v3 和附加许可，第三方组件保留各自许可。 [GPL v3](LICENSE) · [附加许可](LICENSE-EXCEPTION.md) · [第三方声明](THIRD_PARTY_NOTICES.md)

迁移计划和验收清单记录了从 Pane 的移植进度。 [迁移计划](docs/pane-rust-gpui-kit-plan.md) · [验收清单](docs/pane-rust-todo.md)
