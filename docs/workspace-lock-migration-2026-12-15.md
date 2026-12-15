# 工作区锁文件迁移记录

基于 `7331753` 的两份锁文件，以主程序锁文件为解析起点，加入截图包并由 Cargo 统一依赖图。固定的 GPUI、snow-draw 和 snow-shot Git 修订保持原值。以下列出旧版本未原样保留的条目，未列条目仍存在于新锁文件。

统一后的图包含 918 个包，Debug 工作区源码构建通过，Release、测试和严格检查另行记录。离线解析使用本机已缓存索引与依赖，部分补丁版本收敛至共同可解析的版本。本次没有主动升级框架。

## Pane.Rust

| 包 | 旧版本 | 新图中的版本 |
| --- | --- | --- |
| `mio` | 1.2.5 | 1.2.4 |
| `rand` | 0.10.4 | 0.10.3, 0.8.8, 0.9.5 |
| `rangemap` | 1.9.0 | 1.8.0 |
| `taffy` | 0.15.1 | 0.15.0 |
| `unicode-properties` | 0.1.5 | 0.1.3 |
| `zeroize` | 1.9.2 | 1.9.1 |

## Pane.Capture.Rust

| 包 | 旧版本 | 新图中的版本 |
| --- | --- | --- |
| `android_system_properties` | 0.1.7 | 0.1.6 |
| `async-fs` | 2.3.0 | 2.2.0 |
| `async-process` | 2.6.0 | 2.5.0 |
| `async-signal` | 0.2.15 | 0.2.14 |
| `async-task` | 4.8.0 | 4.7.1 |
| `bit-vec` | 0.10.2 | 0.10.1, 0.9.1 |
| `calloop-wayland-source` | 0.4.2 | 0.4.1 |
| `cc` | 1.14.0 | 1.12.0 |
| `chrono` | 0.4.46 | 0.4.45 |
| `find-msvc-tools` | 0.1.18 | 0.1.16 |
| `fontconfig-parser` | 0.5.9 | 0.5.8 |
| `futures-lite` | 2.7.0 | 2.6.1 |
| `getrandom` | 0.4.4 | 0.2.17, 0.3.4, 0.4.3 |
| `gimli` | 0.34.1 | 0.34.0 |
| `indexmap` | 2.15.0 | 2.14.2 |
| `mac-notification-sys` | 0.6.16 | 0.6.15 |
| `memchr` | 2.8.4 | 2.8.3 |
| `moxcms` | 0.8.2 | 0.8.1 |
| `pin-project-lite` | 0.2.19 | 0.2.18 |
| `polling` | 3.12.0 | 3.11.0 |
| `pxfm` | 0.2.1 | 0.1.30 |
| `r-efi` | 7.2.0 | 5.3.0, 6.0.0 |
| `rangemap` | 1.9.0 | 1.8.0 |
| `roxmltree` | 0.21.3 | 0.20.0, 0.21.2 |
| `rustc-hash` | 2.1.4 | 1.1.0, 2.1.3 |
| `serde` | 1.0.230 | 1.0.229 |
| `serde_core` | 1.0.230 | 1.0.229 |
| `serde_derive` | 1.0.230 | 1.0.229 |
| `serde_json` | 1.0.157 | 1.0.154 |
| `signal-hook-registry` | 1.4.9 | 1.4.8 |
| `siphasher` | 1.0.5 | 1.0.4 |
| `socket2` | 0.6.7 | 0.6.5 |
| `tokio` | 1.54.2 | 1.54.1 |
| `tracing-attributes` | 0.1.32 | 0.1.31 |
| `tracing-core` | 0.1.37 | 0.1.36 |
| `unicode-segmentation` | 1.14.0 | 1.13.3 |
| `which` | 8.0.7 | 8.0.6 |
| `xcursor` | 0.3.12 | 0.3.11 |
| `zeroize` | 1.9.2 | 1.9.1 |
| `zocket` | 0.2.1 | 已无依赖 |
| `zruntime` | 0.2.5 | 0.2.4 |
