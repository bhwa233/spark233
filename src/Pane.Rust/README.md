# spark233

This Windows preview implements the first parts of the [Pane migration plan](../../docs/pane-rust-gpui-kit-plan.md). The crate follows the [GPUI Kit getting-started scaffold](https://github.com/longbridge/gpui-kit/blob/v0.12.0/website/docs/getting-started.md). It uses Kit's application bootstrap, root view, search input, and virtualized list. The launcher indexes the current user's and all users' Start menu shortcuts.

## Build

Use Rustup and an x64 Visual Studio Developer PowerShell with the C++ desktop workload and Windows SDK installed. Run this from the repository root.

```powershell
Set-Location src/Pane.Rust
cargo build --release --locked
.\target\release\spark233.exe
```

The project pins Rust 1.100.1, GPUI Kit 0.12.0, and the upstream GPUI snapshot 0.3.15 through the lockfile.

## Package

Prepare a single staging directory with the x64 release components below. Install the .NET 10 SDK to build the standalone setup EXE. Run the packaging scripts from the repository root in the same Developer PowerShell used to build the app.

| Staged path | Source |
| --- | --- |
| `Pane.Native.dll` | Run [build-native.ps1](../../scripts/build-native.ps1) from the repository root |
| `NativeCapture/`, `NativeOcr/` | Complete components from the locked [native capture and OCR build](../Pane.Capture/README.md) |
| `TrafficService/` | Service ZIP, adjacent manifest, and `Pane.TrafficSetup.exe` from [the traffic build](../Pane.Traffic/README.md) with `-WithSetupPreflight` |
| `DictionaryData/` | `Pane-ECDICT-v1.zip` and its checksum from [the dictionary packaging script](../../scripts/package-dictionary.ps1) |

The locked ECDICT database can be reproduced on Windows with Python 3.12.7 and its bundled SQLite 3.45.3. Run the [pinned dictionary generator](https://github.com/bhwa233/galaxy-tools/tree/6156e9396873bb8b50440309ec572a362fc8a0d5/scripts/dictionary) with `--source-dir` and `--output <source-directory>/ecdict.sqlite`, then save its generated `provenance.json` with LF line endings. Pass that directory to `package-dictionary.ps1 -SourceDirectory` to verify all three files and create the ZIP.

```powershell
./scripts/package-rust-portable.ps1 -NativePayloadRoot ./out/native-payload
./scripts/package-rust-setup.ps1 -NativePayloadRoot ./out/native-payload
```

Use the dictionary panel's **Import dictionary** action to select the bundled ZIP. Open **Network Traffic** and choose **Install process service** when the service is missing. The bundled helper verifies its release signature before Windows requests administrator confirmation for the current account. For release builds, follow the [traffic helper signing procedure](../Pane.Traffic/README.md).

## Install and uninstall

Run `dist/spark233-setup/spark233-setup.exe`. The EXE contains the full application payload and starts spark233 after installation. The default install directory is `%LOCALAPPDATA%\Programs\spark233`. Use `-InstallDir` to choose another directory or `-Autostart` to start spark233 when you sign in. You can also run `install-spark233.ps1` from the same bundle and launch from the Start menu.

To remove spark233, quit it from the tray and uninstall it from Windows Installed apps. You can also run `uninstall-spark233.ps1` in the install directory. Uninstall keeps your data in `%LOCALAPPDATA%\PaneRust`. If spark233 changed the system Win+V settings, uninstall restores them. Sign out and back in to reload the shortcut.

## Release and update

Tag the Rust release as `spark233-v<Cargo.toml version>`. Attach `spark233-setup.exe` and a `SHA256SUMS.txt` containing that EXE's checksum to the GitHub release. The local setup directory's checksum file covers every file in that bundle. To prepare the two release assets after packaging, run the following from the repository root.

```powershell
$release = New-Item -ItemType Directory -Path 'dist/spark233-release' -Force
$installer = Copy-Item -LiteralPath 'dist/spark233-setup/spark233-setup.exe' -Destination $release.FullName -PassThru
$hash = (Get-FileHash -LiteralPath $installer.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
"$hash  spark233-setup.exe" | Set-Content -LiteralPath (Join-Path $release.FullName 'SHA256SUMS.txt') -Encoding Ascii
```

The client looks for stable spark233 tags in Releases on bhwa233/spark233. A configured mirror can return a single GitHub-style release object with the same assets.

The client verifies the setup EXE against its SHA-256 before quitting. Setup waits for the old process, installs the full payload into the registered installation or the active portable directory, and restarts spark233. An existing manual install keeps its registered directory and sign-in preference.

## Run

- `Alt+Space` toggles the launcher.
- `Alt+V` opens clipboard history. Click the history panel to focus it, then press Enter to paste the selected item or Shift+Enter to paste text or file paths as plain text.
- `Ctrl+Alt+N` opens the notes manager. Notes autosave, and the clock button opens the selected note's version history.
- Open Words from the tray or from a clipboard history item. To open it from selected text or the clipboard with a global shortcut, set a Words hotkey in Settings. Leave the field blank to clear the binding.
- Search for `gj`, `shutdown`, or a request such as `shutdown 30 min` in the launcher to open the power timer. The notification area icon provides another entry point to the panels.
- Type a shortcut name to filter results. Select with the arrow keys or mouse and press Enter or click to open it.
- Escape hides the launcher and returns focus to the previous window. `Ctrl+Q` exits from the launcher.
- Pass `--autostart` to start with the launcher hidden.

The preview stores clipboard history and notes in `%LOCALAPPDATA%\PaneRust`. Set `PANE_RUST_DATA_DIR` before launch to use another directory. A Windows message thread owns each global shortcut and releases it on exit. The launcher builds its index at startup.

## Super Panel plugins

Declare `selection.read` in `permissions` and set `extensions.superPanel` to `true`. Set `extensions.superPanelKinds` to the selection types the plugin handles. The default is `text`.

- `text` sends `{"kind":"text","text":"selected text"}`.
- `files` sends `{"kind":"files","paths":["C:/Example/a.txt","C:/Example/b.png"]}` in Explorer selection order.
- `image` sends `{"kind":"image","path":"C:/Example/b.png"}` for a single Explorer file with a recognized image extension. File actions remain available for that selection.

`super/actions` receives only the selection kind. The host sends the selected data in `super/action` when the user runs an action. See the [reference plugin](examples/reference_plugin.rs) and its [manifest](examples/reference/manifest.json).

While handling `super/action`, send `{"jsonrpc":"2.0","method":"$/progress","params":{"id":42,"delta":"partial text"}}` with the request ID to append a text fragment. Send a final response with the same request ID. When the user stops the action or closes the panel, the host sends `$/cancelRequest` and discards subsequent fragments for that request.

For a text selection, the final result `{"kind":"replaceSelection","text":"replacement"}` requires `selection.write`. The host offers Replace after completion when it has captured the original control. Pressing Replace checks the current permission and confirms that the original control and selection still match before pasting.

## Plugin panels and host requests

Launcher search results require `id` and `title`. They may include `detail`, a text `preview`, and an `icon` path relative to the installed plugin directory. The selected result's menu lists any `actions`, each with an `id` and `label`. Pressing Enter still sends `launcher/action` with just the result `id`. Choosing a menu item also sends its ID in `action`.

Set an action's optional `attachment` to `"text"` or `"files"` to enable it only for that type of current launcher attachment. The plugin must have `attachments.read`. Only invoking the attachment action sends `attachment`, as either `{"kind":"text","text":"…"}` or `{"kind":"files","paths":["…"]}`. For an icon example, the reference plugin uses `echo.png` when that file is present in its installed directory.

List tool panels in `extensions.panels`. Add their names to `extensions.trayPanels` to show them in the notification-area menu. Set `extensions.tabPanels` to a map of exact launcher queries to panel names. For example, the reference plugin opens its panel when the query is `echo panel` and the user presses Tab. The built-in AI and translation prefixes retain priority.

Set `extensions.settings` to the name of the plugin's settings page. The host opens it from the plugin's Configure button and uses the regular `view/open` and `view/action` protocol with `kind: "settings"`. The reference plugin demonstrates a setting that lasts for the plugin session.

Authorized plugins can call `host/clipboard/read` with `clipboard.read` to read the current text. The result is a string or `null` when the clipboard contains no text. Call `host/clipboard/write` with `clipboard.write` and `{"text":"…"}` to replace the Windows clipboard with plain text. The host returns `true` after a successful write or an error if Windows rejects the operation. Text containing a null character is invalid.

Call `host/shell/open` with `shell.open` and `{"target":"…"}` to open a target through Windows without requesting elevation.

With `notification.show`, call `host/notification/show` with `{"text":"Build finished"}`. The tray icon must be enabled. The notification title is the plugin's display name. Windows accepts up to 63 UTF-16 code units for that title and 255 for the message, excluding the terminators. The host reports errors for oversized input. A successful reply means Windows accepted the request for delivery under the system's notification settings.

`host/config/get` takes `{"key":"mode"}` and requires `config.read`. It returns the stored JSON value or `null`. `host/config/set` takes `{"key":"mode","value":"compact"}` and requires `config.write`. Each plugin has its own settings. To sync specific keys, declare the `sync.settings` permission and list those keys in the manifest's `syncSettings` array. The host queues only those keys for encrypted sync and checks that the plugin is enabled at the start of each sync. Other keys stay on the device.

Selecting Plugins in a backup includes device-local configuration files and a snapshot of declared synchronized settings. Restoring the snapshot replaces any pending upload for the restored keys. A later plugin edit can queue a new upload.

## Window host probe

Run `.\target\release\spark233.exe --autostart --window-probe` to show a topmost desktop test card and start the launcher and clipboard panel hidden. In this mode, `Ctrl+Alt+Shift+R` toggles the launcher so the regular preview can keep using `Alt+Space`. `Alt+V` opens or hides clipboard history.

The clipboard panel opens without taking focus. Clicking the text gives it focus and Escape returns focus to the prior window. The close button destroys the panel and releases its hotkey. The test card stays passive and can be closed with its close button.

## Verification

The Windows x64 Release build was exercised with a real Start menu shortcut. The shared host check covered active launcher activation and focus return, passive clipboard reveal and click-to-focus, and topmost card display and clicks without activation. It checked clipboard hotkey reuse after destroying its window, Enter opening the matching shortcut, and launcher hotkey reuse after clean exit.

Mixed-DPI movement, live switching between light and dark themes, and a full performance comparison remain to be verified. This preview searches Start menu shortcuts by name. The broader Pane search providers are planned for the next launcher milestone.

## Source

- `src/main.rs` reads the preview arguments.
- `src/app.rs` starts the GPUI app, opens the windows and runs the background tasks.
- `src/app/window_host.rs` owns window policies, hotkeys and tasks.
- `src/ui.rs` renders the GPUI Kit views and routes UI actions to the app.
- `src/launcher.rs` reads and searches shortcuts.
- `src/platform.rs` supplies Windows known folders, hotkeys, focus, and Shell opening.
