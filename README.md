# spark233

spark233 是基于 Rust 和 GPUI Kit 的 Windows x64 工具箱，集成应用启动器、剪贴板历史、截图与 OCR、便签、离线词典、翻译、鼠标手势和插件。

本仓库从 Pane 的 Rust 版本独立导入，包含基线提交及导入时工作区中的 spark233 改动。 [导入基线](https://github.com/bhwa233/Pane/tree/583e371b1ddab05f0b9a8ca83c6222b14799ca04) · [Pane 上游](https://github.com/LBEILC/Pane)

## 构建和运行

安装 Rustup、PowerShell 7、Visual Studio C++ 桌面开发组件和 Windows SDK。在 x64 Visual Studio Developer PowerShell 中，从仓库根目录执行以下命令。Rustup 会读取项目的工具链锁定文件。

```powershell
Push-Location src/Pane.Rust
cargo build --release --locked
cargo test --release --locked
Pop-Location
./scripts/build-native.ps1
Copy-Item ./out/native-payload/Pane.Native.dll ./src/Pane.Rust/target/release/
./src/Pane.Rust/target/release/spark233.exe
```

用 `Ctrl+Alt+Shift+L` 打开启动器，`Ctrl+Alt+Shift+C` 打开剪贴板历史。托盘菜单提供其他功能入口。 [快捷键、数据目录和插件接口](src/Pane.Rust/README.md)

## 安装包

独立安装 EXE 使用 .NET 10 SDK 和 NativeAOT。将 x64 截图、OCR、流量服务及词典载荷准备到 `out/native-payload` 后，在同一开发者 PowerShell 执行以下命令。

```powershell
./scripts/package-rust-setup.ps1 -NativePayloadRoot ./out/native-payload
```

产物为 `dist/spark233-setup/spark233-setup.exe`。更新器读取本仓库 Releases 的稳定 `spark233-v*` 标签，并校验安装 EXE 的 SHA-256。 [载荷目录、便携包与发布步骤](src/Pane.Rust/README.md#package)

## 同步和许可

同步 Worker 及 D1 迁移位于 `cloud-sync/`。客户端默认配对站点为 `https://own.bhwa233.com`。自行部署需填写对应环境的数据库 ID 并配置配对密钥。 [同步 Worker 文档](cloud-sync/README.md)

项目沿用 Pane 的 GPL v3 和附加许可，第三方组件保留各自许可。 [GPL v3](LICENSE) · [附加许可](LICENSE-EXCEPTION.md) · [第三方声明](THIRD_PARTY_NOTICES.md)

迁移计划和验收清单记录了从 Pane 的移植进度。 [迁移计划](docs/pane-rust-gpui-kit-plan.md) · [验收清单](docs/pane-rust-todo.md)
