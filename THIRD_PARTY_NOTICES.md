# Third-party notices

Pane's license is in `LICENSE`. Third-party components retain their own licenses.
The spark233 packages place the retained license and notice texts in `ThirdParty/`.
The source copies are under [licenses](licenses/).

The legacy Pane NativeAOT inventory is retained for provenance. The spark233
runtime and sidecar inventory follows below. Versions come from the resolved NuGet packages, not the SDK product name.

| Component | Version | License and source | Included license / notices (under `ThirdParty/`) |
| --- | --- | --- | --- |
| .NET runtime, including runtime code statically linked by NativeAOT into Pane.App, Pane.Setup and Pane.Maintenance | 10.0.13 | MIT and upstream third-party notices; [dotnet/runtime](https://github.com/dotnet/runtime/tree/v10.0.13) | `dotnet-LICENSE.txt`, `dotnet-NOTICES.txt`, `nativeaot-NOTICES.txt` |
| System.Formats.Nrbf, statically linked by NativeAOT into Pane.App for reading NRBF gesture imports | 10.0.0 | MIT and upstream third-party notices; [dotnet/runtime](https://github.com/dotnet/runtime/tree/v10.0.0), [NuGet](https://www.nuget.org/packages/System.Formats.Nrbf/10.0.0) | `dotnet-LICENSE.txt`, `dotnet-NOTICES.txt` |
| Visual C++ runtime statically linked with `/MT`, and C++ standard library code in the native modules | MSVC toolset 14.44.35207 (VS 2022 17.14) | Microsoft runtime / Build Tools terms; STL Apache-2.0 WITH LLVM-exception; [Microsoft license directory](https://visualstudio.microsoft.com/license-terms/), [STL](https://github.com/microsoft/STL/tree/vs-2022-17.14) | `VisualStudio-BuildTools-LICENSE.docx`, `VisualCpp-Runtime-LICENSE.docx` (originals; corresponding `.txt` files are text extractions), `MSVC-STL-LICENSE.txt` |
| Microsoft.WindowsAppSDK.WinUI | 2.3.9 | Microsoft Windows App SDK binary license; [NuGet](https://www.nuget.org/packages/Microsoft.WindowsAppSDK.WinUI/2.3.9) | `WindowsAppSDK-LICENSE.txt`, `WinUI-NOTICE.txt` |
| Microsoft.WindowsAppSDK.InteractiveExperiences | 2.1.9 | Microsoft Windows App SDK binary license; [NuGet](https://www.nuget.org/packages/Microsoft.WindowsAppSDK.InteractiveExperiences/2.1.9) | `WindowsAppSDK-LICENSE.txt` |
| Microsoft.WindowsAppSDK.Foundation | 2.3.12 | Microsoft Windows App SDK binary license; [NuGet](https://www.nuget.org/packages/Microsoft.WindowsAppSDK.Foundation/2.3.12) | `WindowsAppSDK-LICENSE.txt` |
| Microsoft.Web.WebView2 SDK loader and managed bridge (not the Edge WebView2 browser runtime) | 1.0.3719.77 | BSD-3-Clause and upstream notices; [NuGet](https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3719.77) | `WebView2-LICENSE.txt`, `WebView2-NOTICE.txt` |
| Lucide icons, including Feather-derived icons; selected paths embedded in the application | lucide-static 1.60.0 | ISC / MIT; [Lucide](https://github.com/lucide-icons/lucide) | `Lucide-LICENSE.txt` |
| Unicode Unihan readings, transformed into the bundled pinyin table | 17.0.0 | Unicode License V3; [Unihan data](https://www.unicode.org/Public/17.0.0/ucd/Unihan.zip) | `Unicode-LICENSE.txt` (also `LauncherData/Unicode-LICENSE.txt`) |

Microsoft.WindowsAppSDK.Base 2.0.4 and the Windows SDK build tools are build-time
dependencies. They are not separately shipped runtime components. The upstream
Base notices are retained as `WindowsAppSDK-Base-NOTICE.txt` to preserve the SDK's
notice chain. Upstream notice files describe their complete distributions; their
entries do not imply that all listed build tools are in this installer.

### Native capture

The spark233 packages include a separate `NativeCapture/` payload. Component revisions are recorded in
[`src/Pane.Capture/sources.lock.json`](src/Pane.Capture/sources.lock.json).

| Component | Origin and license | Notice in `NativeCapture/` |
| --- | --- | --- |
| ScreenCapture and Ling | Pinned upstream trees, MIT | `LICENSE.ScreenCapture.txt`, `LICENSE.Ling.txt` |
| Session and editable-pin adapters | Galaxy Tools `fd8f11e`, MIT | `LICENSE.galaxy-tools.txt` |
| Yoga | Vendored by Ling; [upstream MIT](https://github.com/facebook/yoga/blob/042f5013152eb81c1552dec945b88f7b95ca350f/LICENSE) | `LICENSE.Yoga.txt` |
| cgif | Vendored by ScreenCapture; [upstream MIT](https://github.com/dloebl/cgif/blob/b68f18ac125085923cae83b458e019e89feebe25/LICENSE) | `LICENSE.cgif.txt` |
| quirc | Vendored by ScreenCapture; [upstream ISC](https://github.com/dlbeer/quirc/blob/542848dd6b9b0eaa9587bbf25b9bc67bd8a71fca/LICENSE) | `LICENSE.quirc.txt` |
| Lucide toolbar font | `lucide-static` 1.60.0, ISC / MIT; subset embedded in the executable instead of the upstream toolbar font | `LICENSE.Lucide.txt` |

Native capture uses the x64 MSVC runtime statically. Microsoft toolchain notices
are in `ThirdParty/` as listed above. The optional native build does not link
gifski and does not ship the Ling demo font.

### Legacy Pane installed app payload

The installed payload includes WinUI and composition/input DLLs, Windows App
Runtime / resource DLLs and metadata, WebView2Loader.dll and
Microsoft.Web.WebView2.Core.dll, plus the statically linked .NET runtime and the
two data/art components above. It does not bundle Everything, an Edge browser
runtime, or another ChatGPT client. The authentication implementation follows
the public protocol; no copied third-party client implementation was identified.

### Rust + GPUI Kit runtime payload (`src/Pane.Rust`)

The Windows x64 Rust distribution uses the native `spark233.exe` and `Pane.Native.dll` (MSVC runtime as listed above). Direct runtime dependencies in `src/Pane.Rust/Cargo.toml` are listed below.

| Component | Version | License and source |
| --- | --- | --- |
| GPUI Kit (`gpui-kit`, `gpui-component`, `gpui-kit-assets`) | 0.12.0 | Apache-2.0; [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit/tree/v0.12.0) |
| GPUI (`gpui-pre`, `gpui-platform`) | 0.3.15 | Apache-2.0; [Zed Industries / GPUI](https://github.com/zed-industries/zed) |
| AccessKit Windows adapter (`accesskit_windows`, locally patched for UIA offscreen visibility) | 0.35.2 | MIT / Apache-2.0, with Chromium BSD notice; [AccessKit](https://github.com/AccessKit/accesskit). Source and retained notices are in `src/Pane.Rust/vendor/accesskit_windows`; packaged notices are in `ThirdParty/AccessKit/`. |
| SQLite (`rusqlite`, bundled SQLite) | 0.43 | MIT (`rusqlite`) + Public Domain (SQLite) |
| Cryptography (`ring`, `sha2`) | `ring` 0.17, `sha2` 0.11 | Apache-2.0 / ISC / OpenSSL (`ring`), MIT / Apache-2.0 (`sha2`) |
| Windows bindings (`windows`, `windows-sys`) | 0.62 / 0.61 | MIT / Apache-2.0; [microsoft/windows-rs](https://github.com/microsoft/windows-rs) |
| Compression & imaging (`image`, `flate2`) | 0.25 / 1.1 | MIT / Apache-2.0 |
| WGestures XML settings parser (`roxmltree`) | 0.21.2 | MIT / Apache-2.0; [RazrFalcon/roxmltree](https://github.com/RazrFalcon/roxmltree) |
| Serialization, HTTP/URL, async & utilities (`serde`, `serde_json`, `chrono`, `regex`, `url`, `uuid`, `semver`, `base64`, `libloading`, `async-channel`, `async-process`, `futures-lite`, `tempfile`, `raw-window-handle`) | Locked in `src/Pane.Rust/Cargo.lock` | MIT / Apache-2.0 / ISC |

The Rust packages include the `NativeCapture/` notices listed above and the
ImageReader runtime notices in `NativeOcr/legal/`. The
`TrafficService/Pane.TrafficService-x64-preview.zip` archive retains the
sidecar's dependency lockfiles and NuGet notices in `Dependencies/`, along
with its Galaxy Tools license. [Traffic component sources](src/Pane.Traffic/README.md)

`DictionaryData/Pane-ECDICT-v1.zip` includes the derived ECDICT SQLite
database, its MIT license and its source provenance. [ECDICT source revision](https://github.com/skywind3000/ECDICT/tree/ab22ad36302cafc6349a050e2b60894855208055)

## License compatibility status

### Search engine marks

The legacy Pane search-provider marks are documented below. Trademarks belong to their respective owners; inclusion does not
imply endorsement or grant trademark rights.

| File | Source | Processing / notice |
| --- | --- | --- |
| `google.png` | [Google branding asset](https://www.gstatic.com/images/branding/googleg/1x/googleg_standard_color_128dp.png) | 128 px PNG, transparent background; Google mark |
| `bing.png` | [Bing favicon](https://www.bing.com/favicon.ico) | Largest ICO frame converted to transparent 32 px PNG; Microsoft mark |
| `bilibili.png` | [Bilibili favicon](https://www.bilibili.com/favicon.ico) | Largest ICO frame converted to transparent 32 px PNG; Bilibili mark |
| `github.png` | [GitHub favicon](https://github.com/favicon.ico) | Largest ICO frame converted to transparent 32 px PNG; GitHub mark |
| `baidu.png` | [Simple Icons 13.21.0 baidu.svg](https://github.com/simple-icons/simple-icons/blob/13.21.0/icons/baidu.svg) | CC0-1.0; rendered once as black on transparent 128 px PNG; Baidu mark |

Simple Icons uses [CC0-1.0](https://creativecommons.org/publicdomain/zero/1.0/).
No SVG renderer is included at runtime for these assets.

MIT, ISC and BSD-3-Clause permit use with GPL-3.0; Unicode License V3 likewise
permits modification and redistribution with its notice retained. These notices
do not relicense Microsoft's distributed binaries.
The STL's Apache-2.0 WITH LLVM-exception is GPL-3.0-compatible. Microsoft's
compiler runtime remains under its own terms; compiler runtime code is considered
under GPL-3.0's System Libraries definition, not relicensed as GPL source.

The actual Windows App SDK NuGet packages include Microsoft's binary license,
even though the public Windows App SDK source repository has an MIT license.
Sections 3(b)(ii), 3(c)(ii), and 4 impose additional distribution/use conditions.
Pane is therefore distributed under GPL-3.0 **with an additional permission under
section 7** (see `LICENSE-EXCEPTION.md`) that allows conveying Pane combined with
the Windows App SDK, the Microsoft Visual C++ runtime libraries, the .NET runtime
and the Microsoft Edge WebView2 SDK. Those Microsoft components remain under their
own license terms listed above; they are not relicensed by Pane.
